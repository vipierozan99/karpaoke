//! Follows the media player and records each song the first time it is
//! heard from start to end, so the worker can analyse it and the fish can
//! perform it from the second time on.
//!
//! Usage: `karpaoke-daemon [--config FILE]`. Without `--config` the settings
//! come from `~/.config/karpaoke/daemon.toml`, or are the defaults if there
//! is no such file.

mod config;
mod listen;
mod mpris;
mod record;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use zbus::Connection;

use config::Config;
use listen::{Event, Listener, Seen, Track};
use mpris::Player;
use record::Recorder;

/// How long to wait before looking again for a player that is not running.
const PLAYER_RETRY: Duration = Duration::from_secs(2);
/// The name a recording has while it is still being made.
const PARTIAL_NAME: &str = "recording.partial.wav";
const RECORDING_NAME: &str = "recording.wav";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let config_path = match (arguments.next().as_deref(), arguments.next()) {
        (None, _) => None,
        (Some("--config"), Some(path)) => Some(PathBuf::from(path)),
        _ => return Err("Usage: karpaoke-daemon [--config FILE]".into()),
    };
    let config = Config::load(config_path.as_deref())?;
    let cache = cache_root().ok_or("Neither XDG_CACHE_HOME nor HOME is set.")?;
    let connection = zbus::block_on(Connection::session())
        .map_err(|e| format!("Could not reach the session bus: {e}"))?;

    let started = Instant::now();
    let mut waiting_said = false;
    loop {
        let found = Player::find(&connection, &config.player)
            .map_err(|e| format!("Could not list the players on the session bus: {e}"))?;
        let Some(player) = found else {
            if !waiting_said {
                eprintln!("Waiting for a player named like \"{}\".", config.player);
                waiting_said = true;
            }
            thread::sleep(PLAYER_RETRY);
            continue;
        };
        eprintln!("Following {}.", player.name);
        follow(&player, &config, &cache, started);
        eprintln!("{} has gone.", player.name);
        waiting_said = false;
    }
}

/// Follow `player` until it goes away.
fn follow(player: &Player, config: &Config, cache: &Path, started: Instant) {
    let mut listener = Listener::new(config.recording);
    let mut recorder: Option<Recorder> = None;
    let poll = Duration::from_secs_f32(config.poll_secs.max(0.01));
    loop {
        let Ok(report) = player.report() else {
            break;
        };
        let seen = Seen {
            at: started.elapsed().as_secs_f64(),
            track: report.track,
            playing: report.playing,
            position: report.position,
        };
        for event in listener.observe(&seen) {
            match event {
                Event::Started(track) => {
                    recorder = start(&track, player, config, cache, seen.position);
                }
                Event::Ended {
                    track,
                    whole,
                    spoilt_by,
                    strayed,
                } => {
                    eprintln!(
                        "  the position strayed {:+.0} to {:+.0} ms from the clock",
                        strayed.0 * 1000.0,
                        strayed.1 * 1000.0
                    );
                    if let Some(recorder) = recorder.take() {
                        finish(recorder, &track, whole, spoilt_by);
                    }
                }
            }
        }
        thread::sleep(poll);
    }
    // The player went away with a song still playing.
    if let Some(recorder) = recorder {
        discard(recorder);
    }
}

/// Start recording `track`, unless there is a recording of it already.
fn start(
    track: &Track,
    player: &Player,
    config: &Config,
    cache: &Path,
    position: f32,
) -> Option<Recorder> {
    let directory = track_dir(cache, &track.id);
    eprintln!("{} - {} ({})", track.artist, track.title, track.id);
    if directory.join(RECORDING_NAME).exists() {
        eprintln!("  heard before");
        return None;
    }
    if !config.recording.enabled {
        return None;
    }
    match Recorder::start(&player.name, &directory.join(PARTIAL_NAME)) {
        Ok(recorder) => {
            eprintln!("  recording, from {position:.2} s in");
            Some(recorder)
        }
        Err(message) => {
            eprintln!("  not recording: {message}");
            None
        }
    }
}

/// Stop a recording, and keep it if the song was heard whole.
fn finish(recorder: Recorder, track: &Track, whole: bool, spoilt_by: Option<&str>) {
    if !whole {
        eprintln!(
            "  not kept: {}",
            spoilt_by.unwrap_or("the listen was not whole")
        );
        discard(recorder);
        return;
    }
    let partial = recorder.path.clone();
    let kept = partial.with_file_name(RECORDING_NAME);
    let details = serde_json::json!({
        "id": track.id,
        "title": track.title,
        "artist": track.artist,
        "length": track.length,
    });
    let result = recorder
        .stop()
        .and_then(|()| fs::rename(&partial, &kept))
        .and_then(|()| fs::write(kept.with_file_name("track.json"), details.to_string()));
    match result {
        Ok(()) => eprintln!("  kept {}", kept.display()),
        Err(e) => eprintln!("  could not keep the recording: {e}"),
    }
}

fn discard(recorder: Recorder) {
    let path = recorder.path.clone();
    let _ = recorder.stop();
    let _ = fs::remove_file(path);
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
