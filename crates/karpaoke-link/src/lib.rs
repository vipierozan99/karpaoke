//! What karpaoke-daemon and its clients, the simulator first, say to each
//! other.
//!
//! The daemon listens on a Unix socket, [`socket_path`]. Each side writes
//! one JSON value per line: the daemon [`Message`]s, a client
//! [`Command`]s. The daemon owns the show: which song, which fish sings
//! what, and how they move. It sends each client the joint targets for
//! the next fraction of a second, every step stamped with when to apply it
//! on [`monotonic_secs`], a clock every program on the machine shares. A
//! client that holds on to them and applies each one on time is not thrown
//! by the daemon, or itself, being late for a moment.

use std::path::PathBuf;

use karpaoke_choreography::{Role, Style};
use karpaoke_core::{Joint, Limits};
use serde::{Deserialize, Serialize};

/// The most fish there can be.
pub const MAX_FISH: usize = 6;

/// A fingerprint of the code the daemon and its clients share: the crates
/// that decide how the fish move and what is said over the socket. Two
/// programs with the same fingerprint move the fish the same way. See
/// `build.rs`.
pub const CODE: &str = env!("KARPAOKE_CODE");

/// One fish's targets, ordered like [`Joint::ALL`], from 0.0 (rest) to 1.0
/// (full travel).
pub type Pose = [f32; Joint::COUNT];

/// From the daemon.
// A few hundred bytes for the show, read and dropped twenty times a second:
// not worth a box.
#[expect(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Message {
    /// What the show is. Sent on connecting and after every change.
    Show(Show),
    /// What every fish should do over the next stretch of time. Each one
    /// takes over from the one before it.
    Frames(Frames),
}

/// What the daemon is putting on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Show {
    /// The song being performed, if any.
    pub song: Option<Song>,
    pub fish_count: usize,
    /// One role per fish, for the song. Empty when there is no song.
    pub cast: Vec<Role>,
    pub style: Style,
    /// The limits the fish are moved within: the strictest of what the
    /// clients' motors can do. None when no client has said.
    #[serde(default)]
    pub limits: Option<Limits>,
    /// The daemon's [`CODE`]. Empty from a daemon too old to say.
    #[serde(default)]
    pub code: String,
}

impl Show {
    /// Whether the daemon was built from different shared code than this
    /// program, so that it may move the fish differently from what this
    /// program shows.
    pub fn from_other_code(&self) -> bool {
        self.code != CODE
    }
}

/// A song the daemon can perform.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    /// Where its `recording.wav` and `analysis.json` are. Times in the
    /// show are seconds into that recording.
    pub directory: PathBuf,
    pub title: String,
    pub artist: String,
}

/// Targets for every fish, a step at a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frames {
    /// When the first step is due, in seconds on [`monotonic_secs`].
    pub from: f64,
    /// Seconds from one step to the next.
    pub step: f32,
    /// Where the song is at `from`, in seconds into its recording.
    pub position: f32,
    pub playing: bool,
    /// Whether the place was found from the song's sound, rather than taken
    /// from what the player says.
    pub by_sound: bool,
    /// For each step, each fish's pose. Already early by the client's
    /// delay, and fitted to the show's limits.
    pub poses: Vec<Vec<Pose>>,
}

/// From a client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// What the client's motors are like. Each client has its own; until it
    /// says, it has no delay and no limits.
    Rig(Rig),
    Style(Style),
    /// One role per fish.
    Cast(Vec<Role>),
    /// How many fish. The cast is made again for that many.
    FishCount(usize),
}

/// What one client's motors are like.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    /// How far ahead of the music to command each joint, in seconds, ordered
    /// like [`Joint::ALL`]: its motor's delay before it moves, plus any
    /// shift to line up what is seen with what is heard. The client's own.
    pub delay: Pose,
    /// What its motors can do, if they are limited. The show is moved
    /// within the strictest limits of all the clients.
    #[serde(default)]
    pub limits: Option<Limits>,
}

/// `value` as one line of the protocol.
///
/// # Panics
///
/// Never: every message and command can be written as JSON.
pub fn line<T: Serialize>(value: &T) -> String {
    let mut line = serde_json::to_string(value).expect("plain data");
    line.push('\n');
    line
}

/// Seconds on the clock the daemon and its clients share: the system's
/// monotonic clock, which only goes forwards and is the same in every
/// program.
pub fn monotonic_secs() -> f64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    now.tv_sec as f64 + now.tv_nsec as f64 / 1e9
}

/// Where the daemon listens: `karpaoke/daemon.sock` in the user's runtime
/// directory, or in `~/.cache/karpaoke/run` if there is none.
pub fn socket_path() -> PathBuf {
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
        .join("daemon.sock")
}

/// The latest frames from the daemon, read at any moment.
#[derive(Clone, Debug, Default)]
pub struct Schedule {
    frames: Option<Frames>,
}

impl Schedule {
    /// Take over from the frames before.
    pub fn take(&mut self, frames: Frames) {
        self.frames = Some(frames);
    }

    pub fn clear(&mut self) {
        self.frames = None;
    }

    /// Each fish's pose at `at`, on [`monotonic_secs`]. Past the last step
    /// the last pose holds, so a late daemon leaves the fish still rather
    /// than limp.
    pub fn poses_at(&self, at: f64) -> Option<&[Pose]> {
        let frames = self.frames.as_ref()?;
        let last = frames.poses.len().checked_sub(1)?;
        let step = ((at - frames.from) / f64::from(frames.step)).floor();
        let index = (step.max(0.0) as usize).min(last);
        Some(&frames.poses[index])
    }

    /// Where the song is at `at`, and whether it is playing.
    pub fn position_at(&self, at: f64) -> Option<(f32, bool)> {
        let frames = self.frames.as_ref()?;
        let since = if frames.playing {
            (at - frames.from) as f32
        } else {
            0.0
        };
        Some((frames.position + since, frames.playing))
    }

    /// Whether the place came from the song's sound.
    pub fn by_sound(&self) -> bool {
        self.frames.as_ref().is_some_and(|frames| frames.by_sound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames() -> Frames {
        Frames {
            from: 100.0,
            step: 0.01,
            position: 30.0,
            playing: true,
            by_sound: true,
            poses: (0..20).map(|i| vec![[i as f32 / 20.0, 0.0, 1.0]]).collect(),
        }
    }

    #[test]
    fn a_message_is_one_line_of_json_and_reads_back() {
        let message = Message::Frames(frames());
        let line = line(&message);
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        assert!(line.starts_with("{\"frames\":"));
        assert_eq!(serde_json::from_str::<Message>(&line).unwrap(), message);
        let command: Command = serde_json::from_str(r#"{"fish_count": 3}"#).unwrap();
        assert_eq!(command, Command::FishCount(3));
        let command: Command = serde_json::from_str(r#"{"rig": {"delay": [0.1, 0, 0]}}"#).unwrap();
        assert_eq!(
            command,
            Command::Rig(Rig {
                delay: [0.1, 0.0, 0.0],
                limits: None
            })
        );
    }

    #[test]
    fn each_step_is_applied_in_its_time_and_the_last_one_holds() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.poses_at(100.0), None);
        schedule.take(frames());
        assert_eq!(schedule.poses_at(99.0).unwrap()[0][0], 0.0);
        assert_eq!(schedule.poses_at(100.055).unwrap()[0][0], 0.25);
        assert_eq!(schedule.poses_at(105.0).unwrap()[0][0], 0.95);
        let (position, playing) = schedule.position_at(100.5).unwrap();
        assert!((position - 30.5).abs() < 1e-4 && playing);
    }
}
