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

/// Steps of [`chase`] per sample in [`fit`].
const FIT_SUBSTEPS: usize = 10;

/// The path within `limits` that arrives at each of `targets`, sampled
/// every `step` seconds, on time: each move starts early enough to land
/// when its target does, and is made smaller where there is not time for
/// all of it.
///
/// It is the motor model run from the last target back to the first. The
/// last sample is taken as settled, so `targets` should run on past the
/// stretch that is wanted by [`fit_horizon`].
pub fn fit(targets: &[f32], limits: &JointLimits, step: f32) -> Vec<f32> {
    let Some(&last) = targets.last() else {
        return Vec::new();
    };
    let dt = step / FIT_SUBSTEPS as f32;
    let (mut position, mut velocity) = (last.clamp(0.0, 1.0), 0.0);
    let mut path = vec![position; targets.len()];
    // Target `i` holds from sample `i` to the next, so going back from
    // sample `i + 1` to sample `i` the joint is going for it.
    for i in (0..targets.len() - 1).rev() {
        for _ in 0..FIT_SUBSTEPS {
            (position, velocity) = chase(position, velocity, targets[i], limits, dt);
        }
        path[i] = position;
    }
    path
}

/// How far past the wanted stretch [`fit`] should be given targets, in
/// seconds, so that what comes after the stretch is taken into account: long
/// enough for the joint to cross its travel twice.
pub fn fit_horizon(limits: &JointLimits) -> f32 {
    (2.0 * limits.time_for(1.0) + 0.1).min(2.0)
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

    #[test]
    fn a_fitted_move_starts_early_and_lands_on_time() {
        let limits = JointLimits {
            max_speed: 5.0,
            max_accel: 1e6,
            max_hold: None,
        };
        let step = 0.01;
        // Out at 0.5 s, back at 1.0 s.
        let targets: Vec<f32> = (0..200)
            .map(|i| if (50..100).contains(&i) { 1.0 } else { 0.0 })
            .collect();
        let path = fit(&targets, &limits, step);
        // A full travel takes 0.2 s: it leaves at 0.3 s and is there at 0.5.
        assert_eq!(path[29], 0.0);
        assert!((path[40] - 0.5).abs() < 0.03, "got {}", path[40]);
        assert!((path[50] - 1.0).abs() < 1e-3, "got {}", path[50]);
        // And it is back at rest just as the target is.
        assert!(path[80] > 0.99 && path[90] < 0.6);
        assert!(path[100] < 1e-3, "got {}", path[100]);
        // No step is faster than the motor.
        assert!(
            path.windows(2)
                .all(|w| (w[1] - w[0]).abs() <= 5.0 * step + 1e-4)
        );
    }

    #[test]
    fn a_move_too_short_for_the_motor_is_made_smaller() {
        let limits = JointLimits {
            max_speed: 2.0,
            max_accel: 1e6,
            max_hold: None,
        };
        // Out for 0.1 s: at 2 travels/s there is time for a fifth each way.
        let targets: Vec<f32> = (0..100)
            .map(|i| if (50..60).contains(&i) { 1.0 } else { 0.0 })
            .collect();
        let peak = fit(&targets, &limits, 0.01).into_iter().fold(0.0, f32::max);
        assert!(peak < 0.6 && peak > 0.15, "got {peak}");
    }
}
