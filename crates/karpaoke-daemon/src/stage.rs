//! The show the daemon puts on: which song, where in it, how many fish,
//! what each one sings and how they all move. The main loop sets the song
//! and its place; clients change the rest; the server reads it all to send
//! the fish their targets.

use std::fs;
use std::path::{Path, PathBuf};

use karpaoke_choreography::{Analysis, Choreographer, Style};
use karpaoke_core::{Joint, Limits};
use karpaoke_link::{Command, Frames, MAX_FISH, Pose, Show, Song};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

/// Steps per batch of frames, and the time between them: 200 ms ahead.
pub const STEPS: usize = 20;
pub const STEP_SECS: f32 = 0.01;

/// Where the song is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Seconds into the recording.
    pub position: f32,
    /// When it was there, on [`karpaoke_link::monotonic_secs`].
    pub at: f64,
    pub playing: bool,
    pub by_sound: bool,
}

/// What is kept from one run to the next.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    fish_count: usize,
    style: Style,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            fish_count: 3,
            style: Style::default(),
        }
    }
}

pub struct Stage {
    song: Option<(Song, Choreographer)>,
    place: Option<Place>,
    saved: Saved,
    /// Where `saved` is kept, if anywhere.
    saved_at: Option<PathBuf>,
    /// The strictest limits of the clients' motors, if any client has said.
    limits: Option<Limits>,
    /// Goes up with every change to what [`Stage::show`] gives, so the
    /// server knows to send it again.
    pub version: u64,
}

impl Stage {
    /// A stage with the fish count and style kept at `saved_at`, if any.
    pub fn new(saved_at: Option<PathBuf>) -> Self {
        let saved = saved_at
            .as_deref()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            song: None,
            place: None,
            saved,
            saved_at,
            limits: None,
            version: 0,
        }
    }

    /// The song in the show, if any.
    pub fn song(&self) -> Option<&Song> {
        self.song.as_ref().map(|(song, _)| song)
    }

    /// Put on `song`, whose analysis is `analysis`, or take the song off.
    pub fn set_song(&mut self, song: Option<(Song, Analysis)>) {
        self.song = song.map(|(song, analysis)| {
            let mut choreographer = Choreographer::new(analysis, self.saved.fish_count);
            choreographer.style = self.saved.style;
            choreographer.limits.clone_from(&self.limits);
            (song, choreographer)
        });
        self.place = None;
        self.version += 1;
    }

    pub fn set_place(&mut self, place: Option<Place>) {
        self.place = place;
    }

    /// Move the fish within `limits`, the strictest of what the clients'
    /// motors can do, or freely if none has said.
    pub fn set_limits(&mut self, limits: Option<Limits>) {
        if limits == self.limits {
            return;
        }
        if let Some(limits) = &limits {
            info!("Moving the fish within {limits:?}.");
        } else {
            info!("No client has limits; moving the fish freely.");
        }
        if let Some((_, choreographer)) = &mut self.song {
            choreographer.limits.clone_from(&limits);
        }
        self.limits = limits;
        self.version += 1;
    }

    /// Carry out what a client asked for. A client's rig is its own
    /// business, and comes to the show only through [`Stage::set_limits`],
    /// so it is not handled here. Gives whether the show changed: a client
    /// may well send what is already so.
    pub fn apply(&mut self, command: Command) -> bool {
        let before = self.show();
        match command {
            Command::Rig(_) => return false,
            Command::Style(style) => self.saved.style = style,
            Command::FishCount(count) => self.saved.fish_count = count.clamp(1, MAX_FISH),
            Command::Cast(cast) => {
                if let Some((_, choreographer)) = &mut self.song
                    && cast.len() == choreographer.fish_count()
                {
                    choreographer.set_cast(cast);
                }
            }
        }
        if let Some((_, choreographer)) = &mut self.song {
            choreographer.style = self.saved.style;
            if choreographer.fish_count() != self.saved.fish_count {
                choreographer.cast_automatically(self.saved.fish_count);
            }
        }
        if self.show() == before {
            return false;
        }
        self.version += 1;
        self.save();
        true
    }

    pub fn show(&self) -> Show {
        Show {
            song: self.song().cloned(),
            fish_count: self.saved.fish_count,
            cast: self
                .song
                .as_ref()
                .map_or_else(Vec::new, |(_, choreographer)| choreographer.cast().to_vec()),
            style: self.saved.style,
            limits: self.limits.clone(),
            code: karpaoke_link::CODE.into(),
        }
    }

    /// Every fish's targets for [`STEPS`] steps from `from`, each joint
    /// `delay` seconds early and fitted to the show's limits. None without
    /// a song and a place in it.
    pub fn frames(&mut self, from: f64, delay: Pose) -> Option<Frames> {
        let place = self.place?;
        let (_, choreographer) = self.song.as_mut()?;
        let position = place.position
            + if place.playing {
                (from - place.at) as f32
            } else {
                0.0
            };
        // Each joint's path, fitted to its limits over the steps and on past
        // them, far enough to see the moves it must start early for.
        let paths: Vec<[Vec<f32>; Joint::COUNT]> = (0..choreographer.fish_count())
            .map(|fish| {
                Joint::ALL.map(|joint| {
                    let limits = self.limits.as_ref().map(|limits| limits.joint(joint));
                    let horizon = match limits {
                        Some(limits) if place.playing => {
                            (karpaoke_actuator::fit_horizon(limits) / STEP_SECS).ceil() as usize
                        }
                        _ => 0,
                    };
                    let targets: Vec<f32> = (0..STEPS + horizon)
                        .map(|step| {
                            let ahead = if place.playing {
                                step as f32 * STEP_SECS
                            } else {
                                0.0
                            };
                            choreographer.target(
                                fish,
                                joint,
                                position + ahead + delay[joint.index()],
                            )
                        })
                        .collect();
                    match limits {
                        Some(limits) => karpaoke_actuator::fit(&targets, limits, STEP_SECS),
                        None => targets,
                    }
                })
            })
            .collect();
        let poses = (0..STEPS)
            .map(|step| {
                paths
                    .iter()
                    .map(|joints| Joint::ALL.map(|joint| joints[joint.index()][step]))
                    .collect()
            })
            .collect();
        Some(Frames {
            from,
            step: STEP_SECS,
            position,
            playing: place.playing,
            by_sound: place.by_sound,
            poses,
        })
    }

    fn save(&self) {
        let Some(path) = &self.saved_at else { return };
        let text = serde_json::to_string_pretty(&self.saved).expect("plain data");
        let written = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(path, text));
        match written {
            Ok(()) => debug!(
                "Show saved to {}: {} fish.",
                path.display(),
                self.saved.fish_count
            ),
            Err(e) => warn!("Could not save the show to {}: {e}", path.display()),
        }
    }
}

/// Where the fish count and style are kept: `karpaoke/show.json` in the
/// user's state directory.
pub fn usual_saved_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("state"))
        })?;
    Some(base.join("karpaoke").join("show.json"))
}

/// The song in `directory`, with its analysis.
///
/// # Errors
///
/// If the analysis cannot be read. The error is a message fit to show the
/// user.
pub fn load_song(directory: &Path, title: &str, artist: &str) -> Result<(Song, Analysis), String> {
    let path = directory.join(crate::ANALYSIS_NAME);
    let analysis = fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|json| Analysis::from_json(&json))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let song = Song {
        directory: directory.to_owned(),
        title: title.to_owned(),
        artist: artist.to_owned(),
    };
    Ok((song, analysis))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A song with a voice from 1 s to 3 s.
    fn analysis() -> Analysis {
        let level: Vec<String> = (0..400)
            .map(|i| {
                if (100..300).contains(&i) {
                    "0.8"
                } else {
                    "0.0"
                }
                .to_owned()
            })
            .collect();
        Analysis::from_json(&format!(
            r#"{{"version":4,"file":"a.wav","duration":4,"envelope_rate":100,
                "beats":{{"times":[0.5,1.0,1.5,2.0,2.5,3.0],"downbeats":[0.5,2.5]}},
                "parts":{{"vocals":{{"presence":0.5,"level":[{}],"spans":[[1.0,3.0]],
                    "events":[]}}}}}}"#,
            level.join(",")
        ))
        .unwrap()
    }

    fn song() -> (Song, Analysis) {
        let song = Song {
            directory: "/nowhere".into(),
            title: "t".into(),
            artist: "a".into(),
        };
        (song, analysis())
    }

    #[test]
    fn frames_run_ahead_by_the_clients_delay_while_the_song_plays() {
        let mut stage = Stage::new(None);
        assert_eq!(stage.frames(10.0, [0.0; 3]), None);
        stage.set_song(Some(song()));
        stage.set_place(Some(Place {
            position: 0.5,
            at: 10.0,
            playing: true,
            by_sound: true,
        }));
        let frames = stage.frames(10.2, [0.5, 0.0, 0.0]).unwrap();
        assert_eq!(frames.poses.len(), STEPS);
        assert!((frames.position - 0.7).abs() < 1e-5);
        let mut expected = Choreographer::new(analysis(), 1);
        for (step, poses) in frames.poses.iter().enumerate() {
            let time = 0.7 + step as f32 * STEP_SECS;
            assert_eq!(poses[0][0], expected.target(0, Joint::Mouth, time + 0.5));
            assert_eq!(poses[0][1], expected.target(0, Joint::Head, time));
        }
        // Paused, every step is the same moment.
        stage.set_place(Some(Place {
            position: 2.0,
            at: 10.0,
            playing: false,
            by_sound: false,
        }));
        let frames = stage.frames(11.0, [0.0; 3]).unwrap();
        assert!(frames.poses.iter().all(|poses| *poses == frames.poses[0]));
        assert!(frames.poses[0][0][0] > 0.5, "the mouth is open mid-song");
    }

    #[test]
    fn within_limits_the_head_starts_early_enough_to_be_there_in_time() {
        let mut stage = Stage::new(None);
        stage.set_song(Some(song()));
        // The head nods on the bar at 0.5 s, then turns out to sing at 0.75 s.
        stage.set_place(Some(Place {
            position: 0.4,
            at: 10.0,
            playing: true,
            by_sound: true,
        }));
        let head = |frames: &Frames, step: usize| frames.poses[step][0][Joint::Head.index()];
        let free = stage.frames(10.0, [0.0; 3]).unwrap();
        assert_eq!(head(&free, 0), 0.0, "freely, it waits");
        assert!(head(&free, 10) > 0.1, "and jumps on the bar");

        // At one travel a second it must be on its way already.
        let speed = 1.0;
        let joint = karpaoke_core::JointLimits {
            max_speed: speed,
            max_accel: 1000.0,
            max_hold: None,
        };
        stage.set_limits(Some(Limits {
            joints: [joint; 3],
            exclusive: Vec::new(),
        }));
        let fitted = stage.frames(10.0, [0.0; 3]).unwrap();
        assert!(head(&fitted, 0) > 0.05, "got {}", head(&fitted, 0));
        let steps: Vec<f32> = (0..STEPS).map(|step| head(&fitted, step)).collect();
        assert!(
            steps
                .windows(2)
                .all(|w| w[1] >= w[0] && w[1] - w[0] <= speed * STEP_SECS + 1e-4),
            "rising, no faster than the motor: {steps:?}"
        );
    }

    #[test]
    fn a_clients_changes_reach_the_show_and_are_kept() {
        let path = std::env::temp_dir().join(format!("karpaoke-show-{}.json", std::process::id()));
        let mut stage = Stage::new(Some(path.clone()));
        stage.set_song(Some(song()));
        let before = stage.version;
        stage.apply(Command::FishCount(3));
        let style = Style {
            tail_flap: 0.25,
            ..Style::default()
        };
        stage.apply(Command::Style(style));
        assert!(stage.version > before);
        let show = stage.show();
        assert_eq!((show.fish_count, show.cast.len()), (3, 3));
        assert_eq!(show.style.tail_flap, 0.25);

        // What is already so, or a cast for the wrong number of fish,
        // changes nothing.
        let version = stage.version;
        assert!(!stage.apply(Command::FishCount(3)));
        assert!(!stage.apply(Command::Cast(vec![karpaoke_choreography::Role::dancer()])));
        assert_eq!(stage.version, version);
        assert_eq!(stage.show().cast.len(), 3);

        let again = Stage::new(Some(path.clone()));
        fs::remove_file(&path).unwrap();
        assert_eq!(again.show().fish_count, 3);
        assert_eq!(again.show().style.tail_flap, 0.25);
    }
}
