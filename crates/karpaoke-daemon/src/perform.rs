//! Following a song that has been analysed: where in it the player is, from
//! its sound.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use tracing::{debug, info};

use crate::RECORDING_NAME;
use crate::listen::{Seen, Track};
use crate::locate::{Found, Locator};
use crate::record::Tap;
use crate::sound;

/// How often the sound is matched against the recording, in seconds.
const EVERY_SECS: f64 = 1.0;
/// How long a place found by the sound is trusted without a new one, in
/// seconds.
const FOUND_KEEPS_SECS: f64 = 3.0;

/// Where the song is, for others to follow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Seconds into the recording, and so into its analysis.
    pub position: f32,
    /// When it was there, on the daemon's clock.
    pub at: f64,
    /// Whether it was found by the sound, rather than taken from the player.
    pub by_sound: bool,
}

/// A song being followed by its sound.
pub struct Performance {
    name: String,
    /// The song.
    pub track: Track,
    /// Where the song's recording and analysis are.
    pub directory: PathBuf,
    tap: Tap,
    locator: Locator,
    /// How far into the song the recording started, as the player saw it.
    recorded_from: f32,
    last_tried: f64,
    /// How far the sound was ahead of the player's position when last
    /// found, in seconds. The player's own position is off by about as much
    /// from one second to the next, so between finds it is put right by
    /// this.
    offset: f32,
    /// The latest place the song was found, if it was found the last time
    /// it was looked for.
    pub found: Option<Found>,
}

impl Performance {
    /// Start following `track`, whose recording and analysis are in
    /// `directory`.
    ///
    /// # Errors
    ///
    /// If the recording cannot be read or the player's sound cannot be
    /// listened to. The error is a message fit to show the user.
    pub fn start(track: &Track, player: &str, directory: &Path) -> Result<Self, String> {
        let name = format!("{} - {}", track.artist, track.title);
        let began = Instant::now();
        let reference = sound::prints_of_file(&directory.join(RECORDING_NAME))?;
        debug!(
            "{name}: read the recording in {} ms.",
            began.elapsed().as_millis()
        );
        let recorded_from = fs::read_to_string(directory.join("track.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|details| details.get("recorded_from")?.as_f64())
            .unwrap_or(0.0) as f32;
        Ok(Self {
            name,
            track: track.clone(),
            directory: directory.to_owned(),
            tap: Tap::start(player)?,
            locator: Locator::new(reference),
            recorded_from,
            last_tried: f64::NEG_INFINITY,
            offset: 0.0,
            found: None,
        })
    }

    /// Where the song is: as last found by its sound if that was lately,
    /// else where the player says, put right by the sound's last word.
    pub fn place(&self, seen: &Seen) -> Place {
        match self.found {
            Some(found) if seen.at - found.at < FOUND_KEEPS_SECS => Place {
                position: found.position,
                at: found.at,
                by_sound: true,
            },
            _ => Place {
                position: seen.position - self.recorded_from + self.offset,
                at: seen.at,
                by_sound: false,
            },
        }
    }

    /// Take in the sound that came since last time, and every so often look
    /// for where it is in the song. `started` is the start of the clock
    /// `seen` is timed on. False once the sound has stopped coming.
    pub fn follow(&mut self, seen: &Seen, started: Instant) -> bool {
        let Some(pieces) = self.tap.take() else {
            return false;
        };
        for (at, piece) in pieces {
            self.locator.hear((at - started).as_secs_f64(), &piece);
        }
        if !seen.playing || seen.at - self.last_tried < EVERY_SECS {
            return true;
        }
        self.last_tried = seen.at;
        let guess = seen.position - self.recorded_from;
        let found = self.locator.locate(seen.at, guess);
        match (found, self.found) {
            (Some(_), None) => info!("{}: found by its sound.", self.name),
            (None, Some(_)) => info!("{}: lost track of its sound.", self.name),
            _ => {}
        }
        if let Some(found) = found {
            self.offset = found.position - guess;
            debug!(
                "{}: {:.2} s in by its sound, the player says {guess:.2} s ({:+.0} ms), alike {:.2}.",
                self.name,
                found.position,
                (guess - found.position) * 1000.0,
                found.likeness
            );
        }
        self.found = found;
        true
    }
}
