//! Models of the motor between a joint target and where the joint really is.
//!
//! Positions are fractions of the joint's travel: 0.0 is rest, 1.0 is full
//! travel. Models are advanced at a fixed step so they behave the same at any
//! frame rate.

use std::collections::VecDeque;

use karpaoke_core::JointLimits;

/// Something that chases a target position, one fixed step at a time.
pub trait Actuator {
    /// Advance one step towards `target` and return the new position.
    fn step(&mut self, target: f32) -> f32;

    fn position(&self) -> f32;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServoParams {
    /// Seconds between a target changing and the joint starting to move.
    pub delay: f32,
    /// How fast the joint can go and speed up.
    pub limits: JointLimits,
}

impl Default for ServoParams {
    /// A guess at a small hobby servo: across its travel in 0.15 s, and up
    /// to that speed in about 20 ms. Not measured.
    fn default() -> Self {
        Self {
            delay: 0.03,
            limits: JointLimits {
                max_speed: 1.0 / 0.15,
                max_accel: 300.0,
                max_hold: None,
            },
        }
    }
}

/// A motor reduced to three things: it starts late, it has a top speed, and
/// it takes time to reach it. It chases each target as fast as it can
/// without overshooting.
///
/// No torque limit, slack or overshoot. Those wait for a real motor to
/// measure. The same model describes a servo and a DC motor with a position
/// sensor and a control loop.
#[derive(Clone, Debug)]
pub struct Servo {
    pub params: ServoParams,
    step: f32,
    position: f32,
    velocity: f32,
    /// The target the servo is acting on now.
    delayed_target: f32,
    /// Targets received but not yet acted on, oldest first.
    pending: VecDeque<f32>,
}

impl Servo {
    /// `step` is the length of one [`Actuator::step`] call in seconds.
    ///
    /// # Panics
    ///
    /// If `step` is not positive.
    pub fn new(params: ServoParams, step: f32) -> Self {
        assert!(step > 0.0, "step must be positive");
        Self {
            params,
            step,
            position: 0.0,
            velocity: 0.0,
            delayed_target: 0.0,
            pending: VecDeque::new(),
        }
    }
}

impl Actuator for Servo {
    fn step(&mut self, target: f32) -> f32 {
        self.pending.push_back(target.clamp(0.0, 1.0));
        let delay_steps = (self.params.delay.max(0.0) / self.step).round() as usize;
        while self.pending.len() > delay_steps {
            // Non-empty: len > delay_steps >= 0.
            self.delayed_target = self.pending.pop_front().unwrap();
        }
        (self.position, self.velocity) = chase(
            self.position,
            self.velocity,
            self.delayed_target,
            &self.params.limits,
            self.step,
        );
        self.position
    }

    fn position(&self) -> f32 {
        self.position
    }
}

/// One step of `dt` seconds of a joint at `position`, moving at `velocity`,
/// going for `target` as fast as `limits` allow without overshooting.
/// Gives the new position and velocity.
///
/// The limits are the same backwards in time, so this run from the end of a
/// stretch to its start gives a path that arrives at every target on time
/// instead of after it.
pub fn chase(
    position: f32,
    velocity: f32,
    target: f32,
    limits: &JointLimits,
    dt: f32,
) -> (f32, f32) {
    let error = target - position;
    let accel = limits.max_accel.max(0.0);
    // The fastest it can go and still stop at the target.
    let wanted = error.signum()
        * limits
            .max_speed
            .max(0.0)
            .min((2.0 * accel * error.abs()).sqrt())
            .min(error.abs() / dt);
    let velocity = velocity + (wanted - velocity).clamp(-accel * dt, accel * dt);
    ((position + velocity * dt).clamp(0.0, 1.0), velocity)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 0.001;

    /// A servo that reaches its top speed at once.
    fn servo(delay: f32, travel_time: f32) -> Servo {
        servo_with(delay, 1.0 / travel_time, 1e6)
    }

    fn servo_with(delay: f32, max_speed: f32, max_accel: f32) -> Servo {
        let limits = JointLimits {
            max_speed,
            max_accel,
            max_hold: None,
        };
        Servo::new(ServoParams { delay, limits }, STEP)
    }

    fn run(servo: &mut Servo, target: f32, seconds: f32) -> f32 {
        for _ in 0..(seconds / STEP).round() as usize {
            servo.step(target);
        }
        servo.position()
    }

    #[test]
    fn stays_still_during_the_delay() {
        let mut s = servo(0.05, 0.1);
        assert_eq!(run(&mut s, 1.0, 0.05), 0.0);
        assert!(run(&mut s, 1.0, 0.001) > 0.0);
    }

    #[test]
    fn moves_at_top_speed() {
        let mut s = servo(0.0, 0.2);
        let halfway = run(&mut s, 1.0, 0.1);
        assert!((halfway - 0.5).abs() < 0.01, "got {halfway}");
    }

    #[test]
    fn reaches_the_target_and_stops() {
        let mut s = servo(0.02, 0.1);
        assert_eq!(run(&mut s, 0.7, 0.5), 0.7);
    }

    #[test]
    fn cannot_follow_a_flap_faster_than_its_travel_time() {
        // 20 Hz square wave: 25 ms per half cycle, 100 ms to cross.
        let mut s = servo(0.0, 0.1);
        let mut peak = 0.0f32;
        for half_cycle in 0..40 {
            let target = if half_cycle % 2 == 0 { 1.0 } else { 0.0 };
            peak = peak.max(run(&mut s, target, 0.025));
        }
        assert!(peak < 0.3, "got {peak}");
    }

    #[test]
    fn takes_time_to_reach_top_speed_and_to_stop() {
        // Up to 5 travels/s in 0.05 s, over an eighth of the travel.
        let mut s = servo_with(0.0, 5.0, 100.0);
        let early = run(&mut s, 1.0, 0.05);
        assert!((early - 0.125).abs() < 0.01, "got {early}");
        // Then cruises, and slows down for the last eighth: 0.25 s in all.
        let late = run(&mut s, 1.0, 0.19);
        assert!(late < 1.0, "got {late}");
        assert!((run(&mut s, 1.0, 0.02) - 1.0).abs() < 0.005);
        assert!(run(&mut s, 1.0, 0.1) == 1.0, "and stops there");
    }

    #[test]
    fn very_fast_limits_are_instant() {
        let mut s = servo_with(0.0, 1000.0, 1e6);
        assert_eq!(run(&mut s, 1.0, STEP), 1.0);
    }
}
