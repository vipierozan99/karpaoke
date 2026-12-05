//! Where in a known song the player is, to the hundredth of a second, from
//! its sound.
//!
//! The player's own idea of the position is only good to a tenth of a second
//! or so, and worse on a busy machine. The sound itself is exact: the last
//! few seconds heard are found in the recording of the song, and the
//! samples, counted as they come, say how long ago that was.

use std::collections::VecDeque;

use crate::sound::{self, FRAME_RATE, HOP, Match, Printer, Prints, RATE};

/// How much of the sound is matched at once, in frames.
const HEARD_FRAMES: usize = 400;
/// The least sound worth matching, in frames.
const FEWEST_FRAMES: usize = 200;
/// How far from where the player says it is the song is looked for, in
/// seconds.
const SEARCH_SECS: f32 = 3.0;
/// How long a stretch of arrivals the clock is set from, in seconds.
const ARRIVALS_SECS: f64 = 2.0;
/// No sound for this long, in seconds, means it stopped, not that it was
/// late: the samples no longer keep time with the clock, so start over.
const GAP_SECS: f64 = 0.5;

/// Where the song had got to at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    /// When, on the daemon's clock.
    pub at: f64,
    /// Seconds into the recording, and so into the analysis made from it.
    pub position: f32,
    /// How alike the sound and the recording were, from 0 to 1.
    pub likeness: f32,
}

/// Follows the sound of one song against its recording.
pub struct Locator {
    reference: Prints,
    printer: Printer,
    heard: Prints,
    /// The number of the first frame in `heard`, counting from the first
    /// sound.
    heard_from: usize,
    /// Mono samples heard so far.
    samples: u64,
    /// For each recent piece of sound: when it came, and when the clock
    /// says the first sample was played if that piece came the moment it
    /// was played.
    arrivals: VecDeque<(f64, f64)>,
}

impl Locator {
    pub fn new(reference: Prints) -> Self {
        Self {
            reference,
            printer: Printer::default(),
            heard: Prints::default(),
            heard_from: 0,
            samples: 0,
            arrivals: VecDeque::new(),
        }
    }

    /// Take in a piece of interleaved stereo sound that came at `at`.
    pub fn hear(&mut self, at: f64, piece: &[i16]) {
        if self
            .arrivals
            .back()
            .is_some_and(|&(last, _)| at - last > GAP_SECS)
        {
            *self = Self::new(std::mem::take(&mut self.reference));
        }
        let mono = sound::to_mono(piece, 2);
        self.samples += mono.len() as u64;
        // A piece can only come after it was played, so the first sample
        // was played no later than this.
        let start = at - self.samples as f64 / f64::from(RATE);
        self.arrivals.push_back((at, start));
        while self
            .arrivals
            .front()
            .is_some_and(|&(when, _)| at - when > ARRIVALS_SECS)
        {
            self.arrivals.pop_front();
        }
        self.printer.feed(&mono, &mut self.heard);
        let extra = self.heard.len().saturating_sub(HEARD_FRAMES);
        self.heard.keep_last(HEARD_FRAMES);
        self.heard_from += extra;
    }

    /// Where the song is, given that the player says `guess` seconds into
    /// the recording at clock time `now`. None if the sound does not line
    /// up clearly with the recording near there.
    pub fn locate(&self, now: f64, guess: f32) -> Option<Found> {
        if self.heard.len() < FEWEST_FRAMES {
            return None;
        }
        // The pieces that came soonest after being played set the clock:
        // on a busy machine most come late, but some still come at once.
        let first_sample = self
            .arrivals
            .iter()
            .map(|&(_, start)| start)
            .fold(f64::INFINITY, f64::min);
        // When the last heard frame was played, and where the player's
        // guess puts the first one in the recording. The time is taken at
        // the newest sound: on a busy machine a few samples can go missing,
        // and counting back across them would put the song behind.
        let span = self.heard.len().min(HEARD_FRAMES);
        let last_frame = self.heard_from + self.heard.len() - 1;
        let last_at = first_sample + (last_frame * HOP) as f64 / f64::from(RATE);
        let since_last = (now - last_at) as f32;
        let guessed = (guess - since_last) * FRAME_RATE - (span - 1) as f32;
        let radius = SEARCH_SECS * FRAME_RATE;
        let Match { frame, likeness } = sound::find(
            &self.reference,
            self.heard.last(HEARD_FRAMES),
            (guessed - radius) as isize,
            (guessed + radius) as isize,
        )?;
        Some(Found {
            at: now,
            position: (frame + (span - 1) as f32) / FRAME_RATE + since_last,
            likeness,
        })
    }
}
