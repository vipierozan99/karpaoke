//! The motors of every fish: what each joint is told to do, and where it has
//! got to.

use std::collections::VecDeque;

use bevy::prelude::*;
use karpaoke_actuator::{Actuator, Servo, ServoParams};
use karpaoke_choreography::Choreographer;
use karpaoke_core::{Joint, JointLimits};

use crate::audio::panel::AudioPanel;
use crate::link::Link;

/// The most fish the simulator shows.
pub const MAX_FISH: usize = 6;
/// Actuator steps per second.
const STEP_HZ: f32 = 1000.0;
const STEP: f32 = 1.0 / STEP_HZ;
/// The most steps taken in one frame. After a long stall the motors skip
/// ahead instead of the frame after it stalling too.
const MAX_STEPS_PER_FRAME: usize = 250;
/// How much of the joints' recent movement is kept for the timeline.
pub const HISTORY_SECS: f32 = 30.0;
/// A jump in song time larger than this is a seek, not playback.
const SEEK_JUMP_SECS: f32 = 0.5;
/// The spacing of a fitted path, as the daemon sends it.
const FIT_STEP: f32 = 0.01;

/// A square wave that replaces the manual target, for judging delay and speed.
#[derive(Clone, Copy)]
pub struct TestWave {
    pub enabled: bool,
    pub hz: f32,
}

/// What drives a joint when no song does. Shared by every fish.
#[derive(Clone, Copy)]
pub struct ManualJoint {
    /// Target set by hand, 0.0 to 1.0.
    pub target: f32,
    pub wave: TestWave,
}

/// Where a fish's motors had got to at one moment of the song.
#[derive(Clone, Copy)]
pub struct PoseSample {
    /// Seconds into the song, on the clock of what is heard.
    pub time: f32,
    /// Position of each joint, indexed like [`Joint::ALL`].
    pub positions: [f32; Joint::COUNT],
}

/// One fish's motors.
pub struct FishRig {
    servos: [Servo; Joint::COUNT],
    /// The target each servo was given on the last step.
    pub targets: [f32; Joint::COUNT],
    /// The joints' movement over the last stretch of continuous playback,
    /// oldest first. Empty unless the fish is following a song.
    pub history: VecDeque<PoseSample>,
}

impl FishRig {
    fn new(params: &[ServoParams; Joint::COUNT]) -> Self {
        Self {
            servos: params.map(|params| Servo::new(params, STEP)),
            targets: [0.0; Joint::COUNT],
            history: VecDeque::new(),
        }
    }

    pub fn position(&self, joint: Joint) -> f32 {
        self.servos[joint.index()].position()
    }

    /// Note where the motors are now, `heard` seconds into the song.
    fn record(&mut self, heard: f32) {
        if let Some(last) = self.history.back() {
            let advanced = heard - last.time;
            if !(0.0..=SEEK_JUMP_SECS).contains(&advanced) {
                // A seek: what was recorded is no longer the recent past.
                self.history.clear();
            } else if advanced == 0.0 {
                // Paused: keep the one sample for this moment up to date.
                self.history.pop_back();
            }
        }
        self.history.push_back(PoseSample {
            time: heard,
            positions: Joint::ALL.map(|joint| self.position(joint)),
        });
        while self
            .history
            .front()
            .is_some_and(|oldest| heard - oldest.time > HISTORY_SECS)
        {
            self.history.pop_front();
        }
    }
}

#[derive(Resource)]
pub struct Rig {
    /// How many fish there should be. The motors, the models and the cast
    /// all follow this.
    pub fish_count: usize,
    pub fish: Vec<FishRig>,
    /// The fish whose joints the timeline shows.
    pub selected: usize,
    /// Servo settings for each joint, the same on every fish.
    pub servo: [ServoParams; Joint::COUNT],
    /// Joints the motors cannot move at the same time.
    pub exclusive: Vec<[Joint; 2]>,
    pub manual: [ManualJoint; Joint::COUNT],
    /// Move to the song when its analysis is loaded, instead of by hand.
    pub follow_song: bool,
    /// Seconds to shift the fish against the audio, to line up what is seen
    /// with what is heard. Positive moves the fish earlier.
    pub sync_offset: f32,
}

impl Default for Rig {
    fn default() -> Self {
        Self {
            fish_count: 3,
            fish: Vec::new(),
            selected: 0,
            servo: [ServoParams::default(); Joint::COUNT],
            exclusive: Vec::new(),
            manual: [ManualJoint {
                target: 0.0,
                wave: TestWave {
                    enabled: false,
                    hz: 2.0,
                },
            }; Joint::COUNT],
            follow_song: true,
            sync_offset: 0.0,
        }
    }
}

impl Rig {
    /// How far ahead of the music to command a joint: its dead time. The
    /// path it is given is fitted to its limits, so it is already early
    /// enough for the joint's speed.
    pub fn delay(&self, joint: Joint) -> f32 {
        self.servo[joint.index()].delay
    }

    /// What the motors can do, the same on every fish.
    pub fn limits(&self) -> karpaoke_core::Limits {
        karpaoke_core::Limits {
            joints: self.servo.map(|servo| servo.limits),
            exclusive: self.exclusive.clone(),
        }
    }

    /// Make the motors match the wanted number of fish and servo settings.
    fn sync(&mut self) {
        self.fish_count = self.fish_count.clamp(1, MAX_FISH);
        self.fish.truncate(self.fish_count);
        while self.fish.len() < self.fish_count {
            self.fish.push(FishRig::new(&self.servo));
        }
        self.selected = self.selected.min(self.fish_count - 1);
        for fish in &mut self.fish {
            for joint in Joint::ALL {
                fish.servos[joint.index()].params = self.servo[joint.index()];
            }
        }
    }
}

/// Advance every motor up to the present, in fixed steps.
pub fn step_actuators(
    mut rig: ResMut<Rig>,
    mut audio: ResMut<AudioPanel>,
    link: Res<Link>,
    time: Res<Time>,
    mut backlog: Local<f32>,
) {
    *backlog += time.delta_secs();
    let steps = ((*backlog / STEP) as usize).min(MAX_STEPS_PER_FRAME);
    *backlog = (*backlog - steps as f32 * STEP).min(STEP);

    let rig = &mut *rig;
    rig.sync();

    // Following the media player, the daemon decides what the fish do and
    // has already put each target early by the motors' lead.
    let scheduled = rig.follow_song
        && link.drives()
        && audio
            .song
            .as_ref()
            .is_some_and(|song| song.followed.is_some());
    let now = karpaoke_link::monotonic_secs();

    // The song's clock and its choreography, if the fish are following one.
    let mut song = audio.song.as_mut().and_then(|song| {
        let choreographer = song.choreographer.as_mut()?;
        // The cast follows the number of fish even while they are driven by
        // hand, so the panel always shows roles for the fish on screen. The
        // daemon casts the songs it follows.
        if choreographer.fish_count() != rig.fish_count && song.followed.is_none() {
            choreographer.cast_automatically(rig.fish_count);
        }
        // Playing here, the fish move within their own motors' limits; the
        // daemon's songs within the show's.
        if song.followed.is_none() {
            let limits = Some(rig.limits());
            if choreographer.limits != limits {
                choreographer.limits = limits;
            }
        }
        let advancing = song.player.is_playing();
        rig.follow_song
            .then_some((song.player.heard_secs(), advancing, choreographer))
    });

    // Playing a song here, each joint's path over this frame's steps,
    // fitted to its motor as the daemon would.
    let offsets = Joint::ALL.map(|joint| rig.delay(joint) + rig.sync_offset);
    let fitted: Option<Vec<[Stretch; Joint::COUNT]>> = match &mut song {
        Some((heard, true, choreographer)) if !scheduled && steps > 0 => {
            let first = *heard - (steps - 1) as f32 * STEP;
            Some(
                (0..rig.fish.len())
                    .map(|fish| {
                        Joint::ALL.map(|joint| {
                            let offset = offsets[joint.index()];
                            Stretch::new(
                                choreographer,
                                (fish, joint),
                                (first + offset, *heard + offset),
                                &rig.servo[joint.index()].limits,
                            )
                        })
                    })
                    .collect(),
            )
        }
        _ => None,
    };

    for step in 0..steps {
        // How long before the present this step is.
        let ago = (steps - 1 - step) as f32 * STEP;
        for joint in Joint::ALL {
            let offset = offsets[joint.index()];
            let manual = rig.manual[joint.index()];
            let by_hand = if manual.wave.enabled {
                let wave_time = time.elapsed_secs() - ago;
                if (wave_time * manual.wave.hz).fract() < 0.5 {
                    1.0
                } else {
                    0.0
                }
            } else {
                manual.target
            };

            let poses = if scheduled {
                link.schedule.poses_at(now - f64::from(ago))
            } else {
                None
            };
            for (index, fish) in rig.fish.iter_mut().enumerate() {
                let target = match &mut song {
                    _ if scheduled => poses
                        .and_then(|poses| poses.get(index))
                        .map_or(0.0, |pose| pose[joint.index()]),
                    Some((heard, advancing, choreographer)) => {
                        // While paused the song's clock stands still, so every
                        // step aims at the same moment and the fish settle
                        // into their pose.
                        let song_time = *heard - if *advancing { ago } else { 0.0 };
                        match &fitted {
                            Some(fitted) => fitted[index][joint.index()].at(song_time + offset),
                            None => choreographer.target(index, joint, song_time + offset),
                        }
                    }
                    None => by_hand,
                };
                fish.targets[joint.index()] = target;
                fish.servos[joint.index()].step(target);
            }
        }
    }

    for fish in &mut rig.fish {
        match &song {
            Some((heard, _, _)) => fish.record(*heard),
            None => fish.history.clear(),
        }
    }
}

/// One joint's path over a stretch of the song, fitted to its motor.
struct Stretch {
    /// Seconds into the song of the first sample.
    from: f32,
    /// Every [`FIT_STEP`] from `from`.
    path: Vec<f32>,
}

impl Stretch {
    /// The path of `joint` of fish number `fish` from `from` to `until`
    /// seconds into the song, within `limits`.
    fn new(
        choreographer: &mut Choreographer,
        (fish, joint): (usize, Joint),
        (from, until): (f32, f32),
        limits: &JointLimits,
    ) -> Self {
        let from = (from / FIT_STEP).floor() * FIT_STEP;
        let wanted = ((until - from) / FIT_STEP).ceil() as usize + 2;
        let horizon = (karpaoke_actuator::fit_horizon(limits) / FIT_STEP).ceil() as usize;
        let targets: Vec<f32> = (0..wanted + horizon)
            .map(|i| choreographer.target(fish, joint, from + i as f32 * FIT_STEP))
            .collect();
        let mut path = karpaoke_actuator::fit(&targets, limits, FIT_STEP);
        path.truncate(wanted);
        Self { from, path }
    }

    /// Where the path is at `time` seconds into the song, between samples.
    fn at(&self, time: f32) -> f32 {
        let place = ((time - self.from) / FIT_STEP).max(0.0);
        let i = (place as usize).min(self.path.len() - 1);
        let next = (i + 1).min(self.path.len() - 1);
        let share = (place - i as f32).clamp(0.0, 1.0);
        self.path[i] + (self.path[next] - self.path[i]) * share
    }
}
