//! Types shared by everything that produces or consumes fish movement.

/// One movable part of the fish.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
