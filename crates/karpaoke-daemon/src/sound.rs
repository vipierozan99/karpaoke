//! Telling where in a song a stretch of its sound comes from.
//!
//! Both the recording of a song and the sound heard live are boiled down to
//! the same thing: how sharply each of a few frequency bands gets louder,
//! every hundredth of a second. Sliding the last few seconds heard along the
//! recording's version finds the one place they line up.

use std::path::Path;
use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

/// The sample rate the recordings and the live sound are taken at.
pub const RATE: u32 = 44_100;
/// Samples from one frame to the next: a hundredth of a second.
pub const HOP: usize = 441;
/// Frames per second.
pub const FRAME_RATE: f32 = RATE as f32 / HOP as f32;
const WINDOW: usize = 2048;
const BANDS: usize = 24;
const LOWEST_HZ: f32 = 60.0;
const HIGHEST_HZ: f32 = 8000.0;
/// How far the best match must stand above any other, as a share of it, to
/// be believed.
const CLEAR_LEAD: f32 = 0.15;
/// Matches less alike than this are not believed at all.
const LEAST_LIKENESS: f32 = 0.4;

/// A sound boiled down, a frame at a time.
#[derive(Clone, Debug, Default)]
pub struct Prints {
    frames: Vec<[f32; BANDS]>,
}

impl Prints {
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// The last `count` frames, or all of them if there are fewer.
    pub fn last(&self, count: usize) -> &[[f32; BANDS]] {
        &self.frames[self.frames.len().saturating_sub(count)..]
    }

    /// Forget all but the last `count` frames.
    pub fn keep_last(&mut self, count: usize) {
        let extra = self.frames.len().saturating_sub(count);
        self.frames.drain(..extra);
    }
}

/// Turns mono samples into prints as they arrive.
pub struct Printer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// Which FFT bins fall in each band.
    bands: [(usize, usize); BANDS],
    /// Samples not yet used up by a frame.
    pending: Vec<f32>,
    /// Each band's loudness in the frame before.
    before: Option<[f32; BANDS]>,
}

impl Default for Printer {
    fn default() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(WINDOW);
        let window = (0..WINDOW)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos())
            .collect();
        let bin_of = |hz: f32| ((hz * WINDOW as f32 / RATE as f32).round() as usize).max(1);
        let ratio = (HIGHEST_HZ / LOWEST_HZ).powf(1.0 / BANDS as f32);
        let bands = std::array::from_fn(|band| {
            let low = bin_of(LOWEST_HZ * ratio.powf(band as f32));
            let high = bin_of(LOWEST_HZ * ratio.powf(band as f32 + 1.0));
            (low, high.max(low + 1))
        });
        Self {
            fft,
            window,
            bands,
            pending: Vec::new(),
            before: None,
        }
    }
}

impl Printer {
    /// Take in more samples, and add a print for every frame they complete.
    pub fn feed(&mut self, samples: &[f32], prints: &mut Prints) {
        self.pending.extend_from_slice(samples);
        let mut buffer = vec![Complex32::default(); WINDOW];
        let mut used = 0;
        while self.pending.len() - used >= WINDOW {
            let frame = &self.pending[used..used + WINDOW];
            for ((slot, sample), weight) in buffer.iter_mut().zip(frame).zip(&self.window) {
                *slot = Complex32::new(sample * weight, 0.0);
            }
            self.fft.process(&mut buffer);
            let loudness: [f32; BANDS] = std::array::from_fn(|band| {
                let (low, high) = self.bands[band];
                let energy: f32 = buffer[low..high].iter().map(Complex32::norm_sqr).sum();
                (energy / (high - low) as f32 + 1e-9).ln()
            });
            // Only a rise counts: it is where a note or a hit starts, and it
            // does not care how loud the song is played.
            let rise = self.before.map_or([0.0; BANDS], |before| {
                std::array::from_fn(|band| (loudness[band] - before[band]).max(0.0))
            });
            self.before = Some(loudness);
            prints.frames.push(rise);
            used += HOP;
        }
        self.pending.drain(..used);
    }
}

/// The prints of a whole WAV file.
///
/// # Errors
///
/// If the file cannot be read or is not a WAV file of 16-bit samples at
/// [`RATE`]. The error is a message fit to show the user.
pub fn prints_of_file(path: &Path) -> Result<Prints, String> {
    let mut reader =
        hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != RATE || spec.bits_per_sample != 16 {
        return Err(format!(
            "{}: expected 16-bit samples at {RATE} Hz",
            path.display()
        ));
    }
    let channels = usize::from(spec.channels.max(1));
    let samples: Vec<i16> = reader
        .samples::<i16>()
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mono = to_mono(&samples, channels);
    let mut prints = Prints::default();
    Printer::default().feed(&mono, &mut prints);
    Ok(prints)
}

/// Interleaved 16-bit samples, mixed down to one channel.
pub fn to_mono(samples: &[i16], channels: usize) -> Vec<f32> {
    samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().map(|&s| f32::from(s)).sum::<f32>() / (32768.0 * channels as f32))
        .collect()
}

/// Where `heard` lines up in `reference`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    /// The reference frame the first heard frame lines up with, to a
    /// fraction of a frame.
    pub frame: f32,
    /// How alike they are there, from 0 to 1.
    pub likeness: f32,
}

/// Find where `heard` lines up in `reference`, starting at frames `from` to
/// `to`. None if nowhere stands out clearly.
pub fn find(reference: &Prints, heard: &[[f32; BANDS]], from: isize, to: isize) -> Option<Match> {
    let span = heard.len();
    let heard_norm = norm(heard);
    if span == 0 || heard_norm == 0.0 {
        return None;
    }
    let last_start = reference.len().checked_sub(span)?.cast_signed();
    let (from, to) = (from.max(0), to.min(last_start));
    if from > to {
        return None;
    }
    let scores: Vec<f32> = (from..=to)
        .map(|start| {
            let start = start as usize;
            let there = &reference.frames[start..start + span];
            let dot: f32 = there
                .iter()
                .zip(heard)
                .map(|(a, b)| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>())
                .sum();
            let there_norm = norm(there);
            if there_norm == 0.0 {
                0.0
            } else {
                dot / (there_norm * heard_norm)
            }
        })
        .collect();
    let (best, &likeness) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    // The runner-up has to be somewhere else, not the best one's shoulder.
    let elsewhere = scores
        .iter()
        .enumerate()
        .filter(|(i, _)| i.abs_diff(best) > 5)
        .map(|(_, &score)| score)
        .fold(0.0_f32, f32::max);
    if likeness < LEAST_LIKENESS || likeness - elsewhere < CLEAR_LEAD * likeness {
        return None;
    }
    // Between frames: fit a parabola through the peak and its neighbours.
    let at = |i: usize| scores.get(i).copied();
    let nudge = match (best.checked_sub(1).and_then(at), at(best + 1)) {
        (Some(left), Some(right)) => {
            let curve = left - 2.0 * likeness + right;
            if curve < 0.0 {
                (0.5 * (left - right) / curve).clamp(-0.5, 0.5)
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    Some(Match {
        frame: (from + best.cast_signed()) as f32 + nudge,
        likeness,
    })
}

fn norm(frames: &[[f32; BANDS]]) -> f32 {
    frames.iter().flatten().map(|x| x * x).sum::<f32>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something song-like: a random note of random pitch every so often,
    /// over a little noise, from a seed so it is the same every time.
    fn song(secs: f32, seed: u64) -> Vec<f32> {
        let mut state = seed;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 1_000_000) as f32 / 1_000_000.0
        };
        let length = (secs * RATE as f32) as usize;
        let mut samples: Vec<f32> = (0..length).map(|_| (random() - 0.5) * 0.01).collect();
        let mut at = 0;
        while at < length {
            let hz = 80.0 * 60.0_f32.powf(random());
            let note = (RATE as f32 * (0.05 + 0.3 * random())) as usize;
            for (i, sample) in samples[at..].iter_mut().take(note).enumerate() {
                let t = i as f32 / RATE as f32;
                *sample += 0.3 * (std::f32::consts::TAU * hz * t).sin() * (-t * 8.0).exp();
            }
            at += (RATE as f32 * (0.1 + 0.4 * random())) as usize;
        }
        samples
    }

    fn prints(samples: &[f32]) -> Prints {
        let mut prints = Prints::default();
        // Fed in uneven pieces, as a pipe would hand them over.
        let mut printer = Printer::default();
        for piece in samples.chunks(1234) {
            printer.feed(piece, &mut prints);
        }
        prints
    }

    #[test]
    fn a_stretch_of_the_song_is_found_where_it_came_from() {
        let whole = song(30.0, 7);
        let reference = prints(&whole);
        // Four seconds from 12.3 s in, a little quieter, as heard live.
        let start = (12.3 * RATE as f32) as usize;
        let heard: Vec<f32> = whole[start..start + 4 * RATE as usize]
            .iter()
            .map(|s| s * 0.5)
            .collect();
        let heard = prints(&heard);
        let found = find(&reference, heard.last(400), 1000, 1500).expect("a clear match");
        // To within two frames.
        assert!((found.frame - 1230.0).abs() < 2.0, "{found:?}");
        assert!(found.likeness > 0.8, "{found:?}");
    }

    #[test]
    fn another_song_matches_nowhere() {
        let reference = prints(&song(30.0, 7));
        let other = prints(&song(4.0, 99));
        assert_eq!(find(&reference, other.last(400), 0, 2600), None);
    }
}
