//! Following the song in the media player, through karpaoke-daemon.
//!
//! The daemon keeps a small file saying which analysed song is playing and
//! where it is (see its `announce` module). This reads it a few times a
//! second, opens the song the first time it shows up, and keeps the
//! player's clock with it. The sound comes from the media player, not
//! from here.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bevy::prelude::*;
use serde::Deserialize;

use super::panel::AudioPanel;

/// How often the file is read.
const EVERY: Duration = Duration::from_millis(50);
/// A file older than this was left by a daemon that has stopped.
const STALE: Duration = Duration::from_secs(2);

/// What the daemon says is playing.
#[derive(Deserialize)]
struct Announced {
    directory: Option<PathBuf>,
    playing: bool,
    /// Seconds into the recording, at `at`.
    position: Option<f32>,
    /// Seconds since 1970.
    at: Option<f64>,
}

pub fn follow(mut panel: ResMut<AudioPanel>, mut last_read: Local<Option<Instant>>) {
    if !panel.follow || last_read.is_some_and(|at| at.elapsed() < EVERY) {
        return;
    }
    *last_read = Some(Instant::now());

    let playing = read();
    let wanted = playing
        .as_ref()
        .and_then(|playing| playing.directory.clone());
    if let Some(directory) = &wanted
        && panel.followed() != Some(directory.as_path())
    {
        panel.open_followed(directory.clone());
    }

    let Some(song) = panel.song.as_ref().filter(|song| song.followed.is_some()) else {
        return;
    };
    match playing {
        Some(Announced {
            directory: Some(directory),
            playing,
            position: Some(position),
            at: Some(at),
        }) if song.followed.as_ref() == Some(&directory) => {
            let at = UNIX_EPOCH + Duration::from_secs_f64(at.max(0.0));
            song.player.follow(position, at, playing);
        }
        // Nothing the fish can follow is playing: hold still.
        _ => {
            let now = song.player.heard_secs();
            song.player.follow(now, SystemTime::now(), false);
        }
    }
}

/// The daemon's file, if it is there and fresh.
fn read() -> Option<Announced> {
    let path = usual_path();
    let age = fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()?
        .elapsed()
        .unwrap_or_default();
    if age > STALE {
        return None;
    }
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Where the daemon keeps the file: `karpaoke/playing.json` in the user's
/// runtime directory, or in `~/.cache/karpaoke/run` if there is none.
fn usual_path() -> PathBuf {
    let cache = || {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .map(|cache| cache.join("karpaoke").join("run"))
    };
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(cache)
        .unwrap_or_else(std::env::temp_dir)
        .join("karpaoke")
        .join("playing.json")
}
