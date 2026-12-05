//! Telling other programs, the simulator first, which analysed song is
//! playing and where it is.
//!
//! It is a small JSON file, rewritten a few times a second:
//!
//! ```json
//! {"directory": "/home/me/.cache/karpaoke/tracks/…", "playing": true,
//!  "position": 61.84, "at": 1764950000.123, "by": "sound"}
//! ```
//!
//! `directory` holds the song's `recording.wav` and `analysis.json`, or is
//! null when no analysed song is loaded. The song was `position` seconds
//! into the recording at `at`, in seconds since 1970; while it plays, it
//! moves on from there at one second a second. `by` says whether that was
//! found from the sound or taken from the player. The file goes away when
//! the daemon stops.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tracing::{debug, warn};

use crate::perform::Place;

/// The most time between writes, in seconds, so a reader can tell the file
/// from one a stopped daemon left behind.
const EVERY_SECS: f64 = 0.25;

pub struct Announcer {
    path: PathBuf,
    /// What was written last and when, on the daemon's clock.
    last: Option<(serde_json::Value, f64)>,
    failed: bool,
}

impl Announcer {
    pub fn new() -> Self {
        Self {
            path: usual_path(),
            last: None,
            failed: false,
        }
    }

    /// Say what is playing, as of `now` on the daemon's clock.
    pub fn announce(
        &mut self,
        now: f64,
        directory: Option<&Path>,
        playing: bool,
        place: Option<Place>,
    ) {
        let what = json!({
            "directory": directory,
            "playing": playing,
            "by": place.map(|place| if place.by_sound { "sound" } else { "player" }),
        });
        if self
            .last
            .as_ref()
            .is_some_and(|(last, at)| *last == what && now - at < EVERY_SECS)
        {
            return;
        }
        let since_1970 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64());
        let mut full = what.clone();
        full["position"] = json!(place.map(|place| place.position));
        full["at"] = json!(place.map(|place| since_1970 - (now - place.at)));
        self.last = Some((what, now));
        let partial = self.path.with_extension("partial");
        let written = self
            .path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&partial, full.to_string()))
            .and_then(|()| fs::rename(&partial, &self.path));
        match written {
            Ok(()) if self.failed => {
                debug!("Writing {} again.", self.path.display());
                self.failed = false;
            }
            Err(e) if !self.failed => {
                warn!("Could not write {}: {e}", self.path.display());
                self.failed = true;
            }
            _ => {}
        }
    }

    /// Take the file away: nothing is being followed any more.
    pub fn withdraw(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// `karpaoke/playing.json` in the user's runtime directory, which lives in
/// memory, or in the cache if there is none.
pub fn usual_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::cache_root().map(|cache| cache.join("run")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("karpaoke").join("playing.json")
}
