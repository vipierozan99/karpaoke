//! Sending a decoded track to the speakers.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime};

use bevy::log::warn;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};

use super::decode::Track;

/// Value of [`Shared::seek`] when no seek is waiting.
const NO_SEEK: u64 = u64::MAX;

/// State shared between the player's owner and the audio callback.
struct Shared {
    playing: AtomicBool,
    /// Track frame the callback will play next.
    position: AtomicU64,
    /// Track frame to jump to, or [`NO_SEEK`]. The callback takes it.
    seek: AtomicU64,
    /// The latest known pairing of a track frame with the moment it reaches
    /// the speakers. The callback only ever tries the lock, so it never
    /// waits.
    anchor: Mutex<Option<Anchor>>,
}

/// A track frame and the moment it is heard.
#[derive(Clone, Copy)]
struct Anchor {
    frame: f64,
    heard_at: Instant,
}

/// One track, open on the default output device. Starts paused.
///
/// Dropping the player closes the device.
///
/// Or, made with [`Player::following`], a track that plays somewhere else:
/// it makes no sound, and keeps time with what it is told.
pub struct Player {
    track: Arc<Track>,
    shared: Arc<Shared>,
    /// The output thread stops when this is dropped. None when following.
    _stop: Option<mpsc::Sender<()>>,
    /// Where the track playing elsewhere was last said to be.
    followed: Option<Mutex<Followed>>,
}

/// Where a track playing elsewhere was at one moment.
#[derive(Clone, Copy)]
struct Followed {
    position: f32,
    at: SystemTime,
}

impl Player {
    /// Open the default output device for `track`.
    ///
    /// Blocks while the device opens. The error is a message fit to show the
    /// user.
    pub fn new(track: Track) -> Result<Self, String> {
        let track = Arc::new(track);
        let shared = Arc::new(Shared {
            playing: AtomicBool::new(false),
            position: AtomicU64::new(0),
            seek: AtomicU64::new(NO_SEEK),
            anchor: Mutex::new(None),
        });

        // The stream cannot move between threads on every platform, so it
        // lives on a thread of its own until the player is dropped.
        let (opened_tx, opened_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (thread_track, thread_shared) = (track.clone(), shared.clone());
        thread::Builder::new()
            .name("audio-output".into())
            .spawn(move || match open_stream(thread_track, thread_shared) {
                Ok(stream) => {
                    let _ = opened_tx.send(Ok(()));
                    // Returns when the sender is dropped.
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(error) => {
                    let _ = opened_tx.send(Err(error));
                }
            })
            .map_err(|e| format!("Could not start the audio thread: {e}"))?;
        opened_rx
            .recv()
            .map_err(|_| "The audio thread stopped before opening the device.".to_string())??;

        Ok(Self {
            track,
            shared,
            _stop: Some(stop_tx),
            followed: None,
        })
    }

    /// A player for `track` playing somewhere else, which it follows.
    pub fn following(track: Track) -> Self {
        Self {
            track: Arc::new(track),
            shared: Arc::new(Shared {
                playing: AtomicBool::new(false),
                position: AtomicU64::new(0),
                seek: AtomicU64::new(NO_SEEK),
                anchor: Mutex::new(None),
            }),
            _stop: None,
            followed: Some(Mutex::new(Followed {
                position: 0.0,
                at: SystemTime::now(),
            })),
        }
    }

    pub fn is_following(&self) -> bool {
        self.followed.is_some()
    }

    /// Say where the track playing elsewhere was `at`, and whether it is
    /// playing. Only for a player made with [`Player::following`].
    pub fn follow(&self, position: f32, at: SystemTime, playing: bool) {
        if let Some(followed) = &self.followed {
            *followed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Followed { position, at };
            self.shared.playing.store(playing, Ordering::Relaxed);
        }
    }

    /// Where the track playing elsewhere is now, if this player follows one.
    fn followed_secs(&self) -> Option<f32> {
        let followed = *self
            .followed
            .as_ref()?
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let since = if self.is_playing() {
            match SystemTime::now().duration_since(followed.at) {
                Ok(since) => since.as_secs_f32(),
                Err(ahead) => -ahead.duration().as_secs_f32(),
            }
        } else {
            0.0
        };
        Some((followed.position + since).clamp(0.0, self.track.duration_secs()))
    }

    pub fn track(&self) -> &Track {
        &self.track
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    /// Play or pause. Playing a track that has finished starts it again.
    pub fn set_playing(&self, playing: bool) {
        if playing && self.position_frames() >= self.track.frames() as u64 {
            self.shared.seek.store(0, Ordering::Relaxed);
        }
        self.shared.playing.store(playing, Ordering::Relaxed);
    }

    /// Seconds into the track of the audio being sent to the device. What is
    /// heard is behind this by the device's output latency; see
    /// [`Player::heard_secs`].
    pub fn position_secs(&self) -> f32 {
        if let Some(secs) = self.followed_secs() {
            return secs;
        }
        self.position_frames() as f32 / self.track.sample_rate as f32
    }

    /// Seconds into the track of the audio coming out of the speakers right
    /// now. This is the clock the fish moves to.
    ///
    /// It advances smoothly between audio callbacks and allows for the
    /// device's output latency, as far as the device reports it.
    pub fn heard_secs(&self) -> f32 {
        if let Some(secs) = self.followed_secs() {
            return secs;
        }
        let seeking = self.shared.seek.load(Ordering::Relaxed) != NO_SEEK;
        let anchor = *self
            .shared
            .anchor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(anchor) = anchor.filter(|_| self.is_playing() && !seeking) else {
            return self.position_secs();
        };

        let now = Instant::now();
        let since_heard = match now.checked_duration_since(anchor.heard_at) {
            Some(elapsed) => elapsed.as_secs_f64(),
            None => -(anchor.heard_at - now).as_secs_f64(),
        };
        let rate = f64::from(self.track.sample_rate);
        let frame = anchor.frame + since_heard * rate;
        (frame.clamp(0.0, self.track.frames() as f64) / rate) as f32
    }

    pub fn seek_secs(&self, secs: f32) {
        let frame = (secs.max(0.0) * self.track.sample_rate as f32) as u64;
        self.shared
            .seek
            .store(frame.min(self.track.frames() as u64), Ordering::Relaxed);
    }

    fn position_frames(&self) -> u64 {
        // A seek the callback has not taken yet is already where we are, as
        // far as the caller is concerned.
        match self.shared.seek.load(Ordering::Relaxed) {
            NO_SEEK => self.shared.position.load(Ordering::Relaxed),
            pending => pending,
        }
    }
}

fn open_stream(track: Arc<Track>, shared: Arc<Shared>) -> Result<Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No audio output device found.")?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("Could not query the audio output device: {e}"))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let stream = match format {
        SampleFormat::F32 => build_stream::<f32>(&device, config, track, shared),
        SampleFormat::I16 => build_stream::<i16>(&device, config, track, shared),
        SampleFormat::I32 => build_stream::<i32>(&device, config, track, shared),
        SampleFormat::U16 => build_stream::<u16>(&device, config, track, shared),
        other => return Err(format!("Unsupported output sample format: {other}")),
    }
    .map_err(|e| format!("Could not open the audio output device: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("Could not start the audio output device: {e}"))?;
    Ok(stream)
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    track: Arc<Track>,
    shared: Arc<Shared>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let out_channels = config.channels as usize;
    // Track frames consumed per output frame. Not 1.0 when the device runs at
    // a different sample rate from the file.
    let step = f64::from(track.sample_rate) / f64::from(config.sample_rate);
    let mut cursor = 0.0;

    device.build_output_stream(
        config,
        move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
            let first_frame = fill(out, out_channels, &track, &shared, &mut cursor, step);
            let timestamp = info.timestamp();
            let latency = timestamp.playback.duration_since(timestamp.callback);
            if let Ok(mut anchor) = shared.anchor.try_lock() {
                *anchor = Some(Anchor {
                    frame: first_frame,
                    heard_at: Instant::now() + latency,
                });
            }
        },
        |error| warn!("audio output: {error}"),
        None,
    )
}

/// Write the next stretch of the track into `out`, or silence when paused.
///
/// `cursor` is the position in the track, in frames, and may sit between two
/// frames; `step` is how far it moves per output frame. Returns the cursor
/// for the first frame written.
fn fill<T>(
    out: &mut [T],
    out_channels: usize,
    track: &Track,
    shared: &Shared,
    cursor: &mut f64,
    step: f64,
) -> f64
where
    T: Sample + FromSample<f32>,
{
    let frames = track.frames();
    let seek = shared.seek.swap(NO_SEEK, Ordering::Relaxed);
    if seek != NO_SEEK {
        *cursor = seek as f64;
    }
    let first_frame = *cursor;

    let mut playing = shared.playing.load(Ordering::Relaxed);
    for out_frame in out.chunks_mut(out_channels) {
        if playing && *cursor >= frames as f64 {
            *cursor = frames as f64;
            playing = false;
            shared.playing.store(false, Ordering::Relaxed);
        }
        if !playing {
            out_frame.fill(T::EQUILIBRIUM);
            continue;
        }

        // Blend the two track frames either side of the cursor.
        let frame = *cursor as usize;
        let next = (frame + 1).min(frames - 1);
        let blend = (*cursor - frame as f64) as f32;
        let sample = |channel: usize| {
            let a = track.samples[frame * track.channels + channel];
            let b = track.samples[next * track.channels + channel];
            a + (b - a) * blend
        };

        for (channel, out_sample) in out_frame.iter_mut().enumerate() {
            let value = if out_channels == 1 {
                // Mono output: mix every track channel down.
                (0..track.channels).map(sample).sum::<f32>() / track.channels as f32
            } else if track.channels == 1 {
                // Mono track: front left and right only.
                if channel < 2 { sample(0) } else { 0.0 }
            } else if channel < track.channels {
                sample(channel)
            } else {
                0.0
            };
            *out_sample = T::from_sample(value);
        }
        *cursor += step;
    }

    shared.position.store(*cursor as u64, Ordering::Relaxed);
    first_frame
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stereo track whose left channel counts frames and whose right
    /// channel is the negative of that.
    fn ramp(frames: usize) -> Track {
        Track {
            name: String::new(),
            samples: (0..frames).flat_map(|i| [i as f32, -(i as f32)]).collect(),
            channels: 2,
            sample_rate: 48_000,
        }
    }

    fn shared(playing: bool) -> Shared {
        Shared {
            playing: AtomicBool::new(playing),
            position: AtomicU64::new(0),
            seek: AtomicU64::new(NO_SEEK),
            anchor: Mutex::new(None),
        }
    }

    #[test]
    fn paused_writes_silence_and_stays_put() {
        let (track, shared) = (ramp(10), shared(false));
        let mut cursor = 3.0;
        let mut out = [9.0f32; 8];
        fill(&mut out, 2, &track, &shared, &mut cursor, 1.0);
        assert_eq!(out, [0.0; 8]);
        assert_eq!(shared.position.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn plays_frames_in_order_and_reports_position() {
        let (track, shared) = (ramp(10), shared(true));
        let mut cursor = 0.0;
        let mut out = [0.0f32; 6];
        fill(&mut out, 2, &track, &shared, &mut cursor, 1.0);
        assert_eq!(out, [0.0, 0.0, 1.0, -1.0, 2.0, -2.0]);
        assert_eq!(shared.position.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn stops_at_the_end_and_pads_with_silence() {
        let (track, shared) = (ramp(2), shared(true));
        let mut cursor = 0.0;
        let mut out = [9.0f32; 8];
        fill(&mut out, 2, &track, &shared, &mut cursor, 1.0);
        assert_eq!(out, [0.0, 0.0, 1.0, -1.0, 0.0, 0.0, 0.0, 0.0]);
        assert!(!shared.playing.load(Ordering::Relaxed));
        assert_eq!(shared.position.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_seek_is_taken_even_while_paused() {
        let (track, shared) = (ramp(10), shared(false));
        shared.seek.store(7, Ordering::Relaxed);
        let mut cursor = 0.0;
        fill(&mut [0.0f32; 4], 2, &track, &shared, &mut cursor, 1.0);
        assert_eq!(shared.position.load(Ordering::Relaxed), 7);
        assert_eq!(shared.seek.load(Ordering::Relaxed), NO_SEEK);
    }

    #[test]
    fn a_slower_device_skips_through_the_track_faster() {
        // Track at twice the device rate: every other frame.
        let (track, shared) = (ramp(10), shared(true));
        let mut cursor = 0.0;
        let mut out = [0.0f32; 6];
        fill(&mut out, 2, &track, &shared, &mut cursor, 2.0);
        assert_eq!(out, [0.0, 0.0, 2.0, -2.0, 4.0, -4.0]);
    }

    #[test]
    fn a_faster_device_blends_between_frames() {
        let (track, shared) = (ramp(10), shared(true));
        let mut cursor = 0.0;
        let mut out = [0.0f32; 6];
        fill(&mut out, 2, &track, &shared, &mut cursor, 0.5);
        assert_eq!(out, [0.0, 0.0, 0.5, -0.5, 1.0, -1.0]);
    }

    #[test]
    fn mono_output_mixes_the_channels_down() {
        let track = Track {
            name: String::new(),
            samples: vec![1.0, 0.0, 0.5, 0.5],
            channels: 2,
            sample_rate: 48_000,
        };
        let shared = shared(true);
        let mut cursor = 0.0;
        let mut out = [0.0f32; 2];
        fill(&mut out, 1, &track, &shared, &mut cursor, 1.0);
        assert_eq!(out, [0.5, 0.5]);
    }
}
