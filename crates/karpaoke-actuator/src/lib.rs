//! Models of the motor between a joint target and where the joint really is.
//!
//! Positions are fractions of the joint's travel: 0.0 is rest, 1.0 is full
//! travel. Models are advanced at a fixed step so they behave the same at any
//! frame rate.

use std::collections::VecDeque;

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
    /// Seconds to cover the joint's full travel at top speed.
    pub travel_time: f32,
}

impl Default for ServoParams {
    /// A guess at a small hobby servo. Not measured.
    fn default() -> Self {
        Self {
            delay: 0.03,
            travel_time: 0.15,
        }
    }
}

/// A hobby servo reduced to two things: it starts late, and it has a top speed.
///
/// No inertia, torque limit or overshoot. Those wait for a real servo to
/// measure.
#[derive(Clone, Debug)]
pub struct Servo {
    pub params: ServoParams,
    step: f32,
    position: f32,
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

        let error = self.delayed_target - self.position;
        self.position += if self.params.travel_time > 0.0 {
            let max_move = self.step / self.params.travel_time;
            error.clamp(-max_move, max_move)
        } else {
            error
        };
        self.position
    }

    fn position(&self) -> f32 {
        self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 0.001;

    fn servo(delay: f32, travel_time: f32) -> Servo {
        Servo::new(ServoParams { delay, travel_time }, STEP)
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
    fn zero_travel_time_means_instant() {
        let mut s = servo(0.0, 0.0);
        assert_eq!(run(&mut s, 1.0, STEP), 1.0);
    }
}
