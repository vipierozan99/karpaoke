//! Analysing kept recordings with the worker, one at a time, away from the
//! loop that follows the player.
//!
//! Analysis takes a few minutes a song, so the worker runs at the lowest
//! priority and on only a few cores: the player, the recording of the next
//! song and whatever else the machine is doing come first.

use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use rustix::process::{Pid, Signal, kill_process_group};
use tracing::{debug, error, info, warn};

use crate::{ANALYSIS_NAME, PARTIAL_ANALYSIS_NAME, RECORDING_NAME};

/// What the worker says while it works goes here, next to the recording.
const LOG_NAME: &str = "analysis.log";
/// The worker in the checkout the daemon was built from.
const CHECKOUT_WORKER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../worker");

/// Hands song directories to a thread that analyses their recordings in
/// the order they came.
pub struct Analyser {
    queue: Sender<PathBuf>,
    running: Arc<Mutex<Running>>,
}

/// What the thread is doing, shared so it can be stopped from outside.
#[derive(Default)]
struct Running {
    /// The worker's process group, while one runs.
    group: Option<Pid>,
    /// Set once the daemon is stopping: start no more workers.
    stopping: bool,
}

impl Analyser {
    /// Start the thread. `worker` is the worker's project directory; empty
    /// means the one in this checkout. The worker uses up to `threads`
    /// cores; 0 means all of them.
    pub fn start(worker: &str, threads: usize) -> Self {
        let worker = if worker.is_empty() {
            PathBuf::from(CHECKOUT_WORKER)
        } else {
            PathBuf::from(worker)
        };
        let (queue, waiting) = mpsc::channel::<PathBuf>();
        let running = Arc::new(Mutex::new(Running::default()));
        let shared = Arc::clone(&running);
        thread::Builder::new()
            .name("analyser".into())
            .spawn(move || {
                for directory in waiting {
                    analyse(&worker, threads, &directory, &shared);
                }
            })
            .expect("a thread can be started");
        Self { queue, running }
    }

    /// Stop the worker that is running, if any, and start no more.
    pub fn stop(&self) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        running.stopping = true;
        if let Some(group) = running.group {
            // `uv` and the Python under it are in a group of their own, so
            // the signal reaches them all.
            let _ = kill_process_group(group, Signal::TERM);
        }
    }

    /// Analyse the recording in `directory` once those before it are done.
    pub fn queue(&self, directory: PathBuf) {
        debug!("Queued {} for analysis.", directory.display());
        // The thread only stops when the queue does.
        let _ = self.queue.send(directory);
    }
}

/// The song directories under `cache` whose recording has no analysis yet,
/// oldest recording first.
pub fn unanalysed(cache: &Path) -> Vec<PathBuf> {
    let Ok(tracks) = fs::read_dir(cache.join("tracks")) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = tracks
        .flatten()
        .map(|entry| entry.path())
        .filter(|directory| !directory.join(ANALYSIS_NAME).exists())
        .filter_map(|directory| {
            let made = fs::metadata(directory.join(RECORDING_NAME))
                .and_then(|meta| meta.modified())
                .ok()?;
            Some((made, directory))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, directory)| directory).collect()
}

fn analyse(worker: &Path, threads: usize, directory: &Path, running: &Mutex<Running>) {
    let lock = || running.lock().unwrap_or_else(PoisonError::into_inner);
    let name = song_name(directory);
    let partial = directory.join(PARTIAL_ANALYSIS_NAME);
    let log_path = directory.join(LOG_NAME);
    let log = match File::create(&log_path).and_then(|log| Ok((log.try_clone()?, log))) {
        Ok(log) => log,
        Err(e) => {
            error!("{name}: could not create {}: {e}", log_path.display());
            return;
        }
    };
    let started = Instant::now();
    let mut command = Command::new("nice");
    command
        .args(["-n", "19", "uv", "run", "--quiet", "--project"])
        .arg(worker)
        .arg("karpaoke-analyse")
        .arg(directory.join(RECORDING_NAME))
        .arg("--out")
        .arg(&partial)
        .stdin(Stdio::null())
        .stdout(log.0)
        .stderr(log.1)
        // A group of its own, so that stopping the daemon can stop all of
        // it, and a Ctrl-C meant for the daemon does not reach it first.
        .process_group(0);
    if threads > 0 {
        // PyTorch, and the libraries under NumPy, take as many threads as
        // these say, instead of one per core.
        for variable in ["OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS"] {
            command.env(variable, threads.to_string());
        }
    }
    let child = {
        let mut running = lock();
        if running.stopping {
            return;
        }
        let child = command.spawn();
        if let Ok(child) = &child {
            running.group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        }
        child
    };
    let status = child.and_then(|mut child: Child| {
        info!("{name}: analysing.");
        child.wait()
    });
    let stopped = {
        let mut running = lock();
        running.group = None;
        running.stopping
    };
    match status {
        Ok(status) if status.success() => {
            match fs::rename(&partial, directory.join(ANALYSIS_NAME)) {
                Ok(()) => info!(
                    "{name}: analysed in {:.0} s.",
                    started.elapsed().as_secs_f32()
                ),
                Err(e) => error!("{name}: could not keep the analysis: {e}"),
            }
        }
        Ok(_) if stopped => {
            let _ = fs::remove_file(&partial);
            info!("{name}: analysis stopped; it starts again next time.");
        }
        Ok(status) => {
            let _ = fs::remove_file(&partial);
            warn!(
                "{name}: the analysis failed ({status}); see {}.",
                log_path.display()
            );
        }
        Err(e) => error!("{name}: could not run the worker with uv: {e}"),
    }
}

/// "Artist - Title" from the song's `track.json`, or its directory's name.
fn song_name(directory: &Path) -> String {
    let named = fs::read_to_string(directory.join("track.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|track| {
            let field = |key| track.get(key)?.as_str().map(str::to_owned);
            Some(format!("{} - {}", field("artist")?, field("title")?))
        });
    named.unwrap_or_else(|| {
        directory
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recordings_without_an_analysis_are_waiting() {
        let cache = std::env::temp_dir().join(format!("karpaoke-test-{}", std::process::id()));
        let tracks = cache.join("tracks");
        for (name, files) in [
            ("done", &[RECORDING_NAME, ANALYSIS_NAME][..]),
            ("waiting", &[RECORDING_NAME][..]),
            ("unfinished", &[][..]),
        ] {
            fs::create_dir_all(tracks.join(name)).unwrap();
            for file in files {
                fs::write(tracks.join(name).join(file), "").unwrap();
            }
        }
        let found = unanalysed(&cache);
        fs::remove_dir_all(&cache).unwrap();
        assert_eq!(found, [tracks.join("waiting")]);
    }
}
