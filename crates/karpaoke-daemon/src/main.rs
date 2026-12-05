//! Follows the media player and records each song the first time it is
//! heard from start to end, so the worker can analyse it and the fish can
//! perform it from the second time on. It owns the show: on a later listen
//! it finds the place in the song by its sound, works out what every fish
//! should do, and sends that to whoever connects to its socket.
//!
//! Usage: `karpaoke-daemon [--config FILE]`. Without `--config` the settings
//! come from `~/.config/karpaoke/daemon.toml`, or are the defaults if there
//! is no such file. `RUST_LOG=debug` makes it say more.
//!
//! `karpaoke-daemon status` connects to the running daemon and prints what
//! it sends.

mod analyse;
mod config;
mod listen;
mod locate;
mod mpris;
mod perform;
mod record;
mod server;
mod sound;
mod stage;
mod status;
mod tray;

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::time::ChronoLocal;
use zbus::Connection;

use analyse::Analyser;
use config::Config;
use listen::{Event, Listener, Seen, Track};
use mpris::Player;
use perform::Performance;
use record::Recorder;
use stage::Stage;
use tray::{Doing, TrayIcon};

/// How long to wait before looking again for a player that is not running.
const PLAYER_RETRY: Duration = Duration::from_secs(2);
/// The name a recording has while it is still being made.
const PARTIAL_NAME: &str = "recording.partial.wav";
const RECORDING_NAME: &str = "recording.wav";
const ANALYSIS_NAME: &str = "analysis.json";
/// The name an analysis has while the worker is still writing it.
const PARTIAL_ANALYSIS_NAME: &str = "analysis.partial.json";
/// How often to try again to follow a song that is playing by its sound,
/// after finding no analysis or after its sound stopped coming, in seconds.
const RETRY_PERFORMANCE_SECS: f64 = 2.0;
/// And after it could not be followed for some other reason.
const RETRY_FAILED_PERFORMANCE_SECS: f64 = 30.0;
/// An answer from the player that took longer than this is worth a remark.
const SLOW_ANSWER: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            error!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let config = match (arguments.next().as_deref(), arguments.next()) {
        (Some("status"), None) => return status::run(),
        (None, _) => Config::load(None),
        (Some("--config"), Some(path)) => Config::load(Some(Path::new(&path))),
        _ => Err("Usage: karpaoke-daemon [--config FILE] | karpaoke-daemon status".into()),
    };
    // Before anything else, so that what is wrong with the settings can be
    // said the same way as everything after it.
    start_logging(config.as_ref().map_or("info", |config| &config.log_level));
    let config = config?;
    let cache = cache_root().ok_or("Neither XDG_CACHE_HOME nor HOME is set.")?;
    let connection = zbus::block_on(Connection::session())
        .map_err(|e| format!("Could not reach the session bus: {e}"))?;
    clear_partials(&cache);
    let analyser = config.analysis.enabled.then(|| {
        let analyser = Analyser::start(&config.analysis.worker, config.analysis.threads);
        let waiting = analyse::unanalysed(&cache);
        if !waiting.is_empty() {
            info!("Recordings waiting to be analysed: {}.", waiting.len());
        }
        for directory in waiting {
            analyser.queue(directory);
        }
        analyser
    });

    // Asked to stop, by Ctrl-C or by the service manager: finish off the
    // recording and the worker rather than leave them running.
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))
            .map_err(|e| format!("Could not listen for signal {signal}: {e}"))?;
    }

    // Turned on and off from the tray, if there is one.
    let recording = Arc::new(AtomicBool::new(config.recording.enabled));
    let sending = Arc::new(AtomicBool::new(true));
    let tray = config
        .tray
        .then(|| {
            TrayIcon::start(tray::Switches {
                recording: Arc::clone(&recording),
                sending: Arc::clone(&sending),
                stop: Arc::clone(&stop),
            })
        })
        .flatten();
    let waiting = tray::Status {
        player: tray::Following::WaitingFor(config.player.clone()),
        ..tray::Status::default()
    };

    let socket = karpaoke_link::socket_path();
    let stage = Arc::new(Mutex::new(Stage::new(stage::usual_saved_path())));
    server::start(&socket, Arc::clone(&stage), sending, Arc::clone(&stop))?;

    let started = Instant::now();
    // Where the daemon's own clock starts on the clock it shares with its
    // clients.
    let clock_base = karpaoke_link::monotonic_secs() - started.elapsed().as_secs_f64();
    let mut waiting_said = false;
    while !stop.load(Ordering::Relaxed) {
        let found = Player::find(&connection, &config.player)
            .map_err(|e| format!("Could not list the players on the session bus: {e}"))?;
        let Some(player) = found else {
            if let Some(tray) = &tray {
                tray.show(&waiting);
            }
            if !waiting_said {
                info!("Waiting for a player named like \"{}\".", config.player);
                waiting_said = true;
            }
            nap(PLAYER_RETRY, &stop);
            continue;
        };
        info!("Following {}.", player.name);
        let now = Following {
            player: &player,
            config: &config,
            cache: &cache,
            analyser: analyser.as_ref(),
            started,
            clock_base,
            stage: &stage,
            recording: &recording,
            tray: tray.as_ref(),
            stop: &stop,
        };
        if follow(&now) {
            info!("{} has gone.", player.name);
        }
        waiting_said = false;
    }
    if let Some(analyser) = analyser {
        analyser.stop();
    }
    server::close(&socket);
    if let Some(tray) = tray {
        tray.stop();
    }
    info!("Stopped.");
    Ok(())
}

/// Sleep for `length`, or until asked to stop.
fn nap(length: Duration, stop: &AtomicBool) {
    let slice = Duration::from_millis(50);
    let until = Instant::now() + length;
    while !stop.load(Ordering::Relaxed) && Instant::now() < until {
        thread::sleep(slice.min(until.saturating_duration_since(Instant::now())));
    }
}

/// What following a player needs.
struct Following<'a> {
    player: &'a Player,
    config: &'a Config,
    cache: &'a Path,
    analyser: Option<&'a Analyser>,
    /// The start of the clock reports are timed on.
    started: Instant,
    /// `started` on the clock shared with clients.
    clock_base: f64,
    stage: &'a Mutex<Stage>,
    /// Whether to record new songs.
    recording: &'a AtomicBool,
    tray: Option<&'a TrayIcon>,
    stop: &'a AtomicBool,
}

/// Follow the player until it goes away, which gives true, or until asked
/// to stop.
fn follow(now: &Following) -> bool {
    let Following {
        player,
        config,
        cache,
        analyser,
        started,
        clock_base,
        stage,
        recording,
        tray,
        stop,
    } = *now;
    let mut listener = Listener::new(config.recording);
    // The recording in progress, and how far into the song it started.
    let mut recorder: Option<(Recorder, f32)> = None;
    let poll = Duration::from_secs_f32(config.poll_secs.max(0.01));
    // The analysed song being followed by its sound, by id; None beside the
    // id if it could not be.
    let mut performing: Option<Performing> = None;
    let mut gone = false;
    while !stop.load(Ordering::Relaxed) {
        let Ok(report) = player.report() else {
            gone = true;
            break;
        };
        // The position was true at some moment between asking and being
        // answered: take the middle, and say how far out that may be.
        let took = report.answered - report.asked;
        if took > SLOW_ANSWER {
            debug!(
                "The player took {} ms to answer, at {:.1} s.",
                took.as_millis(),
                report.position
            );
        }
        let seen = Seen {
            at: (report.asked - started).as_secs_f64() + took.as_secs_f64() / 2.0,
            slack: took.as_secs_f32() / 2.0,
            track: report.track,
            playing: report.playing,
            position: report.position,
        };
        for event in listener.observe(&seen) {
            match event {
                Event::Started(track) => {
                    let record = recording.load(Ordering::Relaxed);
                    recorder = start(&track, player, record, cache, seen.position)
                        .map(|recorder| (recorder, seen.position));
                }
                Event::Ended {
                    track,
                    whole,
                    spoilt_by,
                    position,
                    strayed,
                } => {
                    debug!(
                        "The position strayed {:+.0} to {:+.0} ms from the clock.",
                        strayed.0 * 1000.0,
                        strayed.1 * 1000.0
                    );
                    if let Some((recorder, from)) = recorder.take() {
                        let kept = finish(recorder, &track, from, whole, spoilt_by, position);
                        if let (Some(directory), Some(analyser)) = (kept, analyser) {
                            analyser.queue(directory);
                        }
                    }
                }
            }
        }
        perform(&mut performing, &seen, player, cache, started);
        let performance = performing.as_ref().and_then(|now| now.performance.as_ref());
        let on_stage = stage_it(stage, performance, &seen, clock_base);
        if let Some(tray) = tray {
            let doing = if recorder.is_some() {
                Doing::Recording
            } else if let Some(by_sound) = on_stage {
                Doing::Performing { by_sound }
            } else if seen.playing && seen.track.is_some() {
                Doing::Listening
            } else {
                Doing::Nothing
            };
            tray.show(&tray::Status {
                player: tray::Following::Player(player.name.clone()),
                song: seen
                    .track
                    .as_ref()
                    .map(|track| format!("{} - {}", track.artist, track.title)),
                doing,
            });
        }
        nap(poll, stop);
    }
    let _ = stage_it(stage, None, &seen_nothing(), clock_base);
    // A song was still playing: its listen is not whole.
    if let Some((recorder, _)) = recorder {
        info!("Dropped the recording in progress.");
        discard(recorder);
    }
    gone
}

/// Put the song being performed, if any, on the stage, at its place. Gives,
/// if a song is on stage, whether its place was found by its sound.
fn stage_it(
    stage: &Mutex<Stage>,
    performance: Option<&Performance>,
    seen: &Seen,
    clock_base: f64,
) -> Option<bool> {
    let mut stage = stage.lock().unwrap_or_else(PoisonError::into_inner);
    let wanted = performance.map(|performance| performance.directory.as_path());
    if stage.song().map(|song| song.directory.as_path()) != wanted {
        let song = performance.and_then(|performance| {
            let track = &performance.track;
            stage::load_song(&performance.directory, &track.title, &track.artist)
                .inspect_err(|message| warn!("Cannot perform it: {message}"))
                .ok()
        });
        if let Some((song, _)) = &song {
            info!("{} - {}: on stage.", song.artist, song.title);
        }
        stage.set_song(song);
    }
    let place = performance.map(|performance| {
        let place = performance.place(seen);
        stage::Place {
            position: place.position,
            at: clock_base + place.at,
            playing: seen.playing,
            by_sound: place.by_sound,
        }
    });
    stage.set_place(place);
    place
        .filter(|_| stage.song().is_some())
        .map(|place| place.by_sound)
}

/// A report of nothing playing.
fn seen_nothing() -> Seen {
    Seen {
        at: 0.0,
        slack: 0.0,
        track: None,
        playing: false,
        position: 0.0,
    }
}

/// The song being played, and its performance if there is one.
struct Performing {
    id: String,
    performance: Option<Performance>,
    /// When to try to start one, on the clock `seen` is timed on, while
    /// there is none.
    next_try: f64,
}

/// Follow the song in `seen` by its sound, once it has been analysed. Its
/// analysis may finish while it plays, and the sound may stop coming and
/// start again, so without a performance it is tried again every so often.
fn perform(
    performing: &mut Option<Performing>,
    seen: &Seen,
    player: &Player,
    cache: &Path,
    started: Instant,
) {
    let Some(track) = &seen.track else {
        *performing = None;
        return;
    };
    if performing.as_ref().is_none_or(|now| now.id != track.id) {
        *performing = Some(Performing {
            id: track.id.clone(),
            performance: None,
            next_try: f64::NEG_INFINITY,
        });
    }
    let Some(now) = performing else { return };
    if let Some(performance) = &mut now.performance {
        if !performance.follow(seen, started) {
            debug!("The sound stopped coming.");
            now.performance = None;
            now.next_try = seen.at + RETRY_PERFORMANCE_SECS;
        }
        return;
    }
    if seen.at < now.next_try {
        return;
    }
    now.next_try = seen.at + RETRY_PERFORMANCE_SECS;
    let directory = track_dir(cache, &track.id);
    if !directory.join(ANALYSIS_NAME).exists() {
        return;
    }
    match Performance::start(track, &player.name, &directory) {
        Ok(performance) => now.performance = Some(performance),
        Err(message) => {
            warn!(
                "{} - {}: cannot follow its sound. {message}",
                track.artist, track.title
            );
            now.next_try = seen.at + RETRY_FAILED_PERFORMANCE_SECS;
        }
    }
}

/// Start recording `track`, unless there is a recording of it already.
fn start(
    track: &Track,
    player: &Player,
    record: bool,
    cache: &Path,
    position: f32,
) -> Option<Recorder> {
    let directory = track_dir(cache, &track.id);
    let name = format!("{} - {}", track.artist, track.title);
    debug!("{name} is {}.", track.id);
    if directory.join(RECORDING_NAME).exists() {
        info!("{name}: heard before.");
        return None;
    }
    if !record {
        info!("{name}: new, and recording is turned off.");
        return None;
    }
    match Recorder::start(&player.name, &directory.join(PARTIAL_NAME)) {
        Ok(recorder) => {
            info!("{name}: new, recording from {position:.2} s in.");
            Some(recorder)
        }
        Err(message) => {
            warn!("{name}: not recording. {message}");
            None
        }
    }
}

/// Stop a recording, and keep it if the song was heard whole. `from` is
/// how far into the song the recording started. Gives the song's directory
/// if the recording was kept.
fn finish(
    recorder: Recorder,
    track: &Track,
    from: f32,
    whole: bool,
    spoilt_by: Option<&str>,
    position: f32,
) -> Option<PathBuf> {
    let name = format!("{} - {}", track.artist, track.title);
    if !whole {
        warn!(
            "{name}: recording not kept, {} at {position:.1} s of {:.1} s.",
            spoilt_by.unwrap_or("the listen was not whole"),
            track.length
        );
        discard(recorder);
        return None;
    }
    let partial = recorder.path.clone();
    let kept = partial.with_file_name(RECORDING_NAME);
    let details = serde_json::json!({
        "id": track.id,
        "title": track.title,
        "artist": track.artist,
        "length": track.length,
        "recorded_from": from,
    });
    let result = recorder
        .stop()
        .and_then(|()| fs::rename(&partial, &kept))
        .and_then(|()| fs::write(kept.with_file_name("track.json"), details.to_string()));
    match result {
        Ok(()) => {
            info!("{name}: kept {}.", kept.display());
            kept.parent().map(Path::to_owned)
        }
        Err(e) => {
            error!("{name}: could not keep the recording: {e}");
            None
        }
    }
}

fn discard(recorder: Recorder) {
    let path = recorder.path.clone();
    let _ = recorder.stop();
    let _ = fs::remove_file(path);
}

/// Remove the recordings and analyses an earlier run left unfinished.
fn clear_partials(cache: &Path) {
    let Ok(tracks) = fs::read_dir(cache.join("tracks")) else {
        return;
    };
    let partials = tracks.flatten().flat_map(|track| {
        [PARTIAL_NAME, PARTIAL_ANALYSIS_NAME].map(|name| track.path().join(name))
    });
    for partial in partials {
        if partial.exists() {
            match fs::remove_file(&partial) {
                Ok(()) => info!("Removed the unfinished {}.", partial.display()),
                Err(e) => warn!("Could not remove {}: {e}", partial.display()),
            }
        }
    }
}

/// Send what the daemon says to the terminal, at `level` and above. Other
/// crates only get to warn. `RUST_LOG`, if set, decides instead. Not on a
/// terminal, as under systemd, there are no colours and no times: the
/// journal adds its own.
fn start_logging(level: &str) {
    let ours = env!("CARGO_CRATE_NAME");
    // The tray's D-Bus connection warns about the bus going away under it
    // when the daemon stops, which is nothing to worry about.
    let others = "warn,zbus=error";
    let chosen = EnvFilter::try_from_env("RUST_LOG")
        .or_else(|_| EnvFilter::try_new(format!("{others},{ours}={level}")));
    let known = chosen.is_ok();
    let logger = tracing_subscriber::fmt()
        .with_env_filter(chosen.unwrap_or_else(|_| EnvFilter::new(format!("{others},{ours}=info"))))
        .with_target(false)
        .with_writer(std::io::stderr);
    if std::io::stderr().is_terminal() {
        logger
            .with_timer(ChronoLocal::new("%H:%M:%S%.3f".into()))
            .init();
    } else {
        logger.without_time().with_ansi(false).init();
    }
    if !known {
        warn!("\"{level}\" is not a log level; using info.");
    }
}

/// Where everything about the song with this id is kept.
fn track_dir(cache: &Path, id: &str) -> PathBuf {
    cache.join("tracks").join(file_name(id))
}

/// A song's id as a name safe to give a directory:
/// `/com/spotify/track/abc` becomes `com-spotify-track-abc`.
fn file_name(id: &str) -> String {
    let safe: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    safe.trim_matches('-').to_owned()
}

fn cache_root() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(base.join("karpaoke"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_songs_id_becomes_a_safe_directory_name() {
        assert_eq!(
            file_name("/com/spotify/track/33AxY0QUitvte6JV6B6uLE"),
            "com-spotify-track-33AxY0QUitvte6JV6B6uLE"
        );
        assert_eq!(file_name("spotify:track:a/../b"), "spotify-track-a----b");
    }
}
