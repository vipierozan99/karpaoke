//! Types shared by everything that produces or consumes fish movement.

use serde::{Deserialize, Serialize};

/// One movable part of the fish.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Joint {
    Mouth,
    Head,
    Tail,
}

impl Joint {
    pub const COUNT: usize = 3;
    pub const ALL: [Joint; Joint::COUNT] = [Joint::Mouth, Joint::Head, Joint::Tail];

    /// Position of this joint in [`Joint::ALL`], for per-joint arrays.
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn name(self) -> &'static str {
        match self {
            Joint::Mouth => "Mouth",
            Joint::Head => "Head",
            Joint::Tail => "Tail",
        }
    }
}

/// Where a joint should be at a given time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointTarget {
    /// Seconds on the audio clock: the moment the listener hears the sample
    /// this target belongs to.
    pub time: f64,
    pub joint: Joint,
    /// 0.0 is the rest pose, 1.0 is full travel.
    pub position: f32,
}

/// What one joint's motor can do, as the hardware says. Positions are
/// fractions of the joint's travel, so speeds are full travels a second.
///
/// Speed and acceleration describe a servo and a DC motor with a position
/// sensor alike. What drives the joint is the firmware's business.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct JointLimits {
    /// Top speed, in full travels a second.
    pub max_speed: f32,
    /// Acceleration, in full travels a second squared.
    pub max_accel: f32,
    /// The longest the joint may be held past half its travel, in seconds,
    /// if there is a limit: a DC motor pushing against its return spring
    /// heats up.
    #[serde(default)]
    pub max_hold: Option<f32>,
}

impl JointLimits {
    /// Seconds to move `size` of the travel from standing to standing, as
    /// fast as the limits allow.
    pub fn time_for(&self, size: f32) -> f32 {
        let size = size.abs();
        let (speed, accel) = (
            self.max_speed.max(f32::EPSILON),
            self.max_accel.max(f32::EPSILON),
        );
        if size < speed * speed / accel {
            // Never reaches top speed: speeds up half the way, slows down
            // the other half.
            2.0 * (size / accel).sqrt()
        } else {
            size / speed + speed / accel
        }
    }

    /// The stricter of `self` and `other` in every way.
    #[must_use]
    pub fn strictest(self, other: Self) -> Self {
        Self {
            max_speed: self.max_speed.min(other.max_speed),
            max_accel: self.max_accel.min(other.max_accel),
            max_hold: match (self.max_hold, other.max_hold) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }
}

/// What a fish's motors can do: each joint's limits, and the joints that
/// cannot move at the same time, such as a head and tail driven by one
/// motor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    /// Ordered like [`Joint::ALL`].
    pub joints: [JointLimits; Joint::COUNT],
    #[serde(default)]
    pub exclusive: Vec<[Joint; 2]>,
}

impl Limits {
    pub fn joint(&self, joint: Joint) -> &JointLimits {
        &self.joints[joint.index()]
    }

    /// Whether `a` and `b` cannot move at the same time.
    pub fn exclusive(&self, a: Joint, b: Joint) -> bool {
        self.exclusive
            .iter()
            .any(|pair| *pair == [a, b] || *pair == [b, a])
    }

    /// Limits that hold for both: the slower speeds, the shorter holds,
    /// and every pair that either cannot move together.
    #[must_use]
    pub fn strictest(&self, other: &Self) -> Self {
        let mut exclusive = self.exclusive.clone();
        for pair in &other.exclusive {
            if !self.exclusive(pair[0], pair[1]) {
                exclusive.push(*pair);
            }
        }
        Self {
            joints: std::array::from_fn(|i| self.joints[i].strictest(other.joints[i])),
            exclusive,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(max_speed: f32, max_accel: f32) -> JointLimits {
        JointLimits {
            max_speed,
            max_accel,
            max_hold: None,
        }
    }

    #[test]
    fn a_long_move_cruises_and_a_short_one_does_not() {
        let joint = limits(5.0, 100.0);
        // Up to speed in 0.05 s over 0.125 of the travel, the same down.
        assert!((joint.time_for(1.0) - (0.2 + 0.05)).abs() < 1e-6);
        assert!((joint.time_for(0.04) - 2.0 * 0.02).abs() < 1e-6);
        assert!((joint.time_for(-0.04) - joint.time_for(0.04)).abs() < 1e-9);
    }

    #[test]
    fn the_strictest_limits_hold_for_both() {
        let a = Limits {
            joints: [JointLimits {
                max_hold: Some(10.0),
                ..limits(5.0, 300.0)
            }; 3],
            exclusive: vec![[Joint::Head, Joint::Tail]],
        };
        let b = Limits {
            joints: [limits(8.0, 100.0); 3],
            exclusive: vec![[Joint::Tail, Joint::Head], [Joint::Mouth, Joint::Head]],
        };
        let both = a.strictest(&b);
        assert_eq!(
            both.joint(Joint::Head),
            &JointLimits {
                max_hold: Some(10.0),
                ..limits(5.0, 100.0)
            }
        );
        assert_eq!(both.exclusive.len(), 2);
        assert!(both.exclusive(Joint::Head, Joint::Mouth));
        assert!(!both.exclusive(Joint::Mouth, Joint::Tail));
    }

    #[test]
    fn limits_read_from_json_without_the_optional_parts() {
        let json = r#"{"joints": [
            {"max_speed": 6, "max_accel": 200},
            {"max_speed": 4, "max_accel": 100, "max_hold": 8},
            {"max_speed": 6, "max_accel": 200}]}"#;
        let read: Limits = serde_json::from_str(json).unwrap();
        assert_eq!(read.joint(Joint::Head).max_hold, Some(8.0));
        assert_eq!(read.exclusive, Vec::<[Joint; 2]>::new());
    }
}
