//! The daemon's socket: clients connect to it, tell the daemon how they
//! want the show, and get every fish's targets a little ahead of time.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use karpaoke_link::{Command, Message, Rig, line, monotonic_secs};
use tracing::{debug, info, warn};

use crate::stage::Stage;

/// How often each client is sent the next stretch of targets. Each batch
/// reaches further ahead than this, so one late batch changes nothing.
const EVERY: Duration = Duration::from_millis(50);
/// A client that cannot take a batch within this long is dropped, so one
/// stuck client does not hold up the rest.
const SEND_TIMEOUT: Duration = Duration::from_millis(20);

/// One connected client.
struct Client {
    /// For the log.
    number: u64,
    writer: UnixStream,
    /// What the client's motors are like, as it last said.
    rig: Arc<Mutex<Rig>>,
    /// Set when the client hangs up. Without a song nothing may be written
    /// to it for a long time, which is when a write would fail.
    gone: Arc<AtomicBool>,
    /// The version of the show it was last sent.
    sent: Option<u64>,
}

/// Listen on `path` and serve `stage` to whoever connects, until `stop`.
/// While `sending` is off, the fish are sent their rest pose instead of the
/// show's.
///
/// # Errors
///
/// If another daemon is already listening there, or the socket cannot be
/// made. The error is a message fit to show the user.
pub fn start(
    path: &Path,
    stage: Arc<Mutex<Stage>>,
    sending: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    if UnixStream::connect(path).is_ok() {
        return Err(format!(
            "Another karpaoke-daemon is already listening on {}.",
            path.display()
        ));
    }
    // A socket a stopped daemon left behind.
    let _ = std::fs::remove_file(path);
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|e| format!("Could not create {}: {e}", directory.display()))?;
    }
    let listener = UnixListener::bind(path)
        .map_err(|e| format!("Could not listen on {}: {e}", path.display()))?;
    info!(
        "Listening on {}, with shared code {}.",
        path.display(),
        karpaoke_link::CODE
    );

    let clients: Arc<Mutex<Vec<Client>>> = Arc::default();
    let accepting = (Arc::clone(&clients), Arc::clone(&stage));
    thread::Builder::new()
        .name("accept".into())
        .spawn(move || accept(&listener, &accepting.0, &accepting.1))
        .map_err(|e| format!("Could not start a thread: {e}"))?;
    thread::Builder::new()
        .name("show".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                send_all(&clients, &stage, sending.load(Ordering::Relaxed));
                thread::sleep(EVERY);
            }
        })
        .map_err(|e| format!("Could not start a thread: {e}"))?;
    Ok(())
}

fn accept(listener: &UnixListener, clients: &Arc<Mutex<Vec<Client>>>, stage: &Arc<Mutex<Stage>>) {
    for (number, stream) in (1..).zip(listener.incoming()) {
        let Ok(stream) = stream else { continue };
        // A send timeout, not a non-blocking socket: the reading half is the
        // same socket, and must wait for what the client says.
        let (Ok(reader), Ok(())) = (
            stream.try_clone(),
            stream.set_write_timeout(Some(SEND_TIMEOUT)),
        ) else {
            continue;
        };
        info!("Client {number} connected.");
        let rig = Arc::new(Mutex::new(Rig::default()));
        let gone = Arc::new(AtomicBool::new(false));
        let reading = (Arc::clone(&rig), Arc::clone(stage), Arc::clone(&gone));
        let spawned = thread::Builder::new()
            .name(format!("client-{number}"))
            .spawn(move || {
                listen(number, reader, &reading.0, &reading.1);
                reading.2.store(true, Ordering::Relaxed);
            });
        if spawned.is_ok() {
            lock(clients).push(Client {
                number,
                writer: stream,
                rig,
                gone,
                sent: None,
            });
        }
    }
}

/// Carry out what a client asks, until it hangs up.
fn listen(number: u64, reader: UnixStream, rig: &Mutex<Rig>, stage: &Mutex<Stage>) {
    for text in BufReader::new(reader).lines() {
        let Ok(text) = text else { break };
        match serde_json::from_str::<Command>(&text) {
            Ok(Command::Rig(new)) => {
                debug!("Client {number} has motors like {new:?}.");
                *lock(rig) = new;
            }
            Ok(command) => {
                let said = format!("{command:?}");
                if lock(stage).apply(command) {
                    info!("Client {number} changed the show: {said}");
                } else {
                    debug!("Client {number} changed nothing: {said}");
                }
            }
            Err(e) => warn!("Client {number} said something unclear: {e}"),
        }
    }
    debug!("Client {number} stopped talking.");
}

/// Send every client what it has not seen of the show, and its next
/// stretch of targets. A client that cannot take them now is dropped: the
/// show does not wait for anyone. Unless `sending`, every pose is the rest
/// pose, but the place in the song still goes out.
fn send_all(clients: &Mutex<Vec<Client>>, stage: &Mutex<Stage>, sending: bool) {
    let mut clients = lock(clients);
    clients.retain(|client| {
        let gone = client.gone.load(Ordering::Relaxed);
        if gone {
            info!("Client {} went away.", client.number);
        }
        !gone
    });
    let mut stage = lock(stage);
    // Within what every client's motors can do. A client that has gone
    // stops counting on the next round.
    let limits = clients
        .iter()
        .filter_map(|client| lock(&client.rig).limits.clone())
        .reduce(|a, b| a.strictest(&b));
    stage.set_limits(limits);
    if clients.is_empty() {
        return;
    }
    let now = monotonic_secs();
    clients.retain_mut(|client| {
        let mut text = String::new();
        if client.sent != Some(stage.version) {
            text.push_str(&line(&Message::Show(stage.show())));
            client.sent = Some(stage.version);
        }
        let delay = lock(&client.rig).delay;
        if let Some(mut frames) = stage.frames(now, delay) {
            if !sending {
                rest(&mut frames);
            }
            text.push_str(&line(&Message::Frames(frames)));
        }
        match client.writer.write_all(text.as_bytes()) {
            Ok(()) => true,
            Err(e) => {
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                    warn!("Client {} fell behind; dropped it.", client.number);
                } else {
                    info!("Client {} went away.", client.number);
                }
                false
            }
        }
    });
}

/// Every fish at rest, at every step.
fn rest(frames: &mut karpaoke_link::Frames) {
    for pose in frames.poses.iter_mut().flatten() {
        *pose = [0.0; karpaoke_core::Joint::COUNT];
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Remove the socket, so clients see at once that the daemon has gone.
pub fn close(path: &PathBuf) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use karpaoke_link::Show;

    #[test]
    fn a_client_hears_the_show_and_is_heard() {
        let path = std::env::temp_dir().join(format!("karpaoke-test-{}.sock", std::process::id()));
        let stage = Arc::new(Mutex::new(Stage::new(None)));
        let stop = Arc::new(AtomicBool::new(false));
        let sending = Arc::new(AtomicBool::new(true));
        start(
            &path,
            Arc::clone(&stage),
            Arc::clone(&sending),
            Arc::clone(&stop),
        )
        .unwrap();
        assert!(start(&path, Arc::clone(&stage), sending, Arc::clone(&stop)).is_err());

        let mut client = UnixStream::connect(&path).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut lines = BufReader::new(client.try_clone().unwrap()).lines();
        let mut next_show = || -> Show {
            loop {
                let text = lines.next().expect("the daemon is there").unwrap();
                if let Message::Show(show) = serde_json::from_str(&text).unwrap() {
                    return show;
                }
            }
        };
        assert_eq!(next_show().fish_count, 3);
        client
            .write_all(line(&Command::FishCount(4)).as_bytes())
            .unwrap();
        assert_eq!(next_show().fish_count, 4);

        // The show takes the client's limits, and lets them go with it.
        let joint = karpaoke_core::JointLimits {
            max_speed: 5.0,
            max_accel: 100.0,
            max_hold: None,
        };
        let limits = karpaoke_core::Limits {
            joints: [joint; 3],
            exclusive: Vec::new(),
        };
        let rig = Rig {
            delay: [0.05; 3],
            limits: Some(limits.clone()),
        };
        client
            .write_all(line(&Command::Rig(rig)).as_bytes())
            .unwrap();
        assert_eq!(next_show().limits, Some(limits));
        drop(next_show);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while lock(&stage).show().limits.is_some() {
            assert!(std::time::Instant::now() < deadline, "the limits stay");
            thread::sleep(Duration::from_millis(10));
        }

        stop.store(true, Ordering::Relaxed);
        close(&path);
    }
}
