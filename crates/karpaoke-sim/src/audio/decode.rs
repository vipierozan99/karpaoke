//! Decoding a whole audio file into memory.

use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

/// A fully decoded audio file.
///
/// Held in memory uncompressed (about 20 MB per minute of stereo) so seeking
/// is instant and the analysis can read any part of it.
pub struct Track {
    /// File name, for display.
    pub name: String,
    /// Interleaved samples: one value per channel for each frame.
    pub samples: Vec<f32>,
    pub channels: usize,
    /// Frames per second.
    pub sample_rate: u32,
}

impl Track {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    pub fn duration_secs(&self) -> f32 {
        self.frames() as f32 / self.sample_rate as f32
    }
}

/// Decode the first audio track of the file at `path`.
///
/// The error is a message fit to show the user.
pub fn decode(path: &Path) -> Result<Track, String> {
    let file = File::open(path).map_err(|e| format!("Could not open the file: {e}"))?;
    let stream = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());

    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }

    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("Not an audio format this can read: {e}"))?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or("The file has no audio track.")?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or("The file's audio track does not say how it is encoded.")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| format!("No decoder for this file's audio: {e}"))?;

    let mut samples = Vec::new();
    let mut packet_samples: Vec<f32> = Vec::new();
    // Channel count and sample rate, taken from the first decoded packet.
    let mut layout = None;

    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // A file cut short still plays up to the cut.
            Err(_) if !samples.is_empty() => break,
            Err(e) => return Err(format!("Could not read the file: {e}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = decoded.spec();
                let packet_layout = (spec.channels().count(), spec.rate());
                if *layout.get_or_insert(packet_layout) != packet_layout {
                    return Err("The file changes channel count or sample rate part way \
                                through, which is not supported."
                        .into());
                }
                packet_samples.resize(decoded.samples_interleaved(), 0.0);
                decoded.copy_to_slice_interleaved(&mut packet_samples);
                samples.extend_from_slice(&packet_samples);
            }
            // A damaged packet is skipped; the rest of the file still plays.
            Err(Error::DecodeError(_)) => {}
            Err(_) if !samples.is_empty() => break,
            Err(e) => return Err(format!("Could not decode the file: {e}")),
        }
    }

    let Some((channels, sample_rate)) = layout.filter(|&(channels, rate)| channels > 0 && rate > 0)
    else {
        return Err("The file contains no audio.".into());
    };
    let name = path
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    Ok(Track {
        name,
        samples,
        channels,
        sample_rate,
    })
}
