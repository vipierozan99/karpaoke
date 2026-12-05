//! For trying the simulator out unattended, from the environment:
//!
//! - `KARPAOKE_LIMITS`: every fish's motor limits at startup, as JSON in the
//!   protocol's form, `{"joints": [{"max_speed": 2, "max_accel": 50,
//!   "max_hold": 8}, …], "exclusive": [["head", "tail"]]}`.
//! - `KARPAOKE_PLAY_FROM`: seconds into the song. Once the song named on
//!   the command line is open, it plays from there.
//! - `KARPAOKE_SCREENSHOT`: a `.png` path. The window is saved there after
//!   `KARPAOKE_SCREENSHOT_AFTER` seconds (10 if not set), and the simulator
//!   quits.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use karpaoke_core::{Joint, Limits};

use crate::audio::panel::AudioPanel;
use crate::rig::Rig;

/// Seconds between taking the screenshot and quitting, for it to be saved.
const SAVE_SECS: f32 = 2.0;

/// Set every fish's motors from `KARPAOKE_LIMITS`, if it is set.
pub fn limits_from_env(mut rig: ResMut<Rig>) {
    let Ok(json) = std::env::var("KARPAOKE_LIMITS") else {
        return;
    };
    match serde_json::from_str::<Limits>(&json) {
        Ok(limits) => {
            for joint in Joint::ALL {
                rig.servo[joint.index()].limits = *limits.joint(joint);
            }
            rig.exclusive = limits.exclusive;
            info!("Motor limits from KARPAOKE_LIMITS.");
        }
        Err(e) => warn!("KARPAOKE_LIMITS is not limits: {e}"),
    }
}

/// Play the song from `KARPAOKE_PLAY_FROM` seconds once it is open, once.
pub fn play_from_env(audio: Res<AudioPanel>, mut started: Local<bool>) {
    if *started {
        return;
    }
    let Some(from) = std::env::var("KARPAOKE_PLAY_FROM")
        .ok()
        .and_then(|secs| secs.parse::<f32>().ok())
    else {
        *started = true;
        return;
    };
    if let Some(song) = &audio.song {
        song.player.seek_secs(from);
        song.player.set_playing(true);
        info!("Playing from {from} s, from KARPAOKE_PLAY_FROM.");
        *started = true;
    }
}

/// Save the window to `KARPAOKE_SCREENSHOT` once the time has come, then
/// quit.
pub fn screenshot_from_env(
    mut commands: Commands,
    time: Res<Time>,
    mut taken: Local<Option<f32>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(path) = std::env::var_os("KARPAOKE_SCREENSHOT").map(PathBuf::from) else {
        return;
    };
    let after = std::env::var("KARPAOKE_SCREENSHOT_AFTER")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(10.0);
    let now = time.elapsed_secs();
    match *taken {
        None if now >= after => {
            info!("Saving the window to {}.", path.display());
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            *taken = Some(now);
        }
        Some(at) if now >= at + SAVE_SECS => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
