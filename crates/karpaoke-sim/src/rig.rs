//! The fish's joints: what each is told to do, and where its motor has got to.

use bevy::prelude::*;
use karpaoke_actuator::{Actuator, Servo, ServoParams};
use karpaoke_core::Joint;

/// Actuator steps per second.
pub const STEP_HZ: f64 = 1000.0;

/// A square wave that replaces the manual target, for judging delay and speed.
#[derive(Clone, Copy)]
pub struct TestWave {
    pub enabled: bool,
    pub hz: f32,
}

pub struct JointState {
    /// Target set by hand, 0.0 to 1.0.
    pub manual_target: f32,
    pub wave: TestWave,
    /// The target the servo was given on the last step.
    pub target: f32,
    pub servo: Servo,
}

#[derive(Resource)]
pub struct Rig {
    pub joints: [JointState; Joint::COUNT],
}

impl Default for Rig {
    fn default() -> Self {
        Self {
            joints: Joint::ALL.map(|_| JointState {
                manual_target: 0.0,
                wave: TestWave {
                    enabled: false,
                    hz: 2.0,
                },
                target: 0.0,
                servo: Servo::new(ServoParams::default(), (1.0 / STEP_HZ) as f32),
            }),
        }
    }
}

impl Rig {
    pub fn position(&self, joint: Joint) -> f32 {
        self.joints[joint.index()].servo.position()
    }
}

pub fn step_actuators(mut rig: ResMut<Rig>, time: Res<Time>) {
    let now = time.elapsed_secs();
    for joint in &mut rig.joints {
        joint.target = if joint.wave.enabled {
            if (now * joint.wave.hz).fract() < 0.5 {
                1.0
            } else {
                0.0
            }
        } else {
            joint.manual_target
        };
        joint.servo.step(joint.target);
    }
}
