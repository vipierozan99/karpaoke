//! The analysis the offline worker writes for a song.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The file layout this code reads. The worker writes the same number.
const FORMAT_VERSION: u32 = 4;

#[derive(Clone, Debug, Deserialize)]
pub struct Analysis {
    /// Length of the song in seconds.
    pub duration: f32,
    /// Values per second in each part's `level` list.
    pub envelope_rate: f32,
    pub beats: Beats,
    /// Every part the worker looked for, by name, including the ones it did
    /// not find in this song.
    pub parts: BTreeMap<String, Part>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Beats {
    /// Every beat, in seconds, in order.
    pub times: Vec<f32>,
    /// The beats that start a bar, in seconds, in order.
    pub downbeats: Vec<f32>,
}

/// One voice or instrument in the song. Every part is described the same
/// way, whatever it is.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Part {
    /// The part's share of the song's loudness, from 0 to about 1.
    pub presence: f32,
    /// Loudness over time, where 1.0 is about as loud as the part gets.
    /// Empty for parts that have none of their own, such as the kick drum.
    pub level: Vec<f32>,
    /// Stretches where the part is playing, as (start, end) in seconds, in
    /// order. Empty when the part is not in the song.
    pub spans: Vec<(f32, f32)>,
    /// The part's notable moments, in time order.
    pub events: Vec<Event>,
}

/// A notable moment in a part: a note, a syllable or a hit starting.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Event {
    /// Seconds from the start of the song.
    pub time: f32,
    /// How sharp the onset is, from 0.0 to 1.0 against the part's sharpest.
    pub strength: f32,
    /// How much it stands out, from 0.0 to 1.0. A sharp, loud onset after a
    /// silence scores highest.
    pub salience: f32,
}

impl Analysis {
    /// Load the cached analysis for the audio file at `audio`, if the worker
    /// has made one.
    ///
    /// # Errors
    ///
    /// If the audio file or an analysis that exists cannot be read. The
    /// error is a message fit to show the user.
    pub fn load_for(audio: &Path) -> Result<Option<Self>, String> {
        let path = Self::cache_path(audio)
            .map_err(|e| format!("Could not read the audio file to find its analysis: {e}"))?;
        let json = match fs::read_to_string(&path) {
            Ok(json) => json,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
        };
        Self::from_json(&json)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Read an analysis from the JSON the worker writes.
    ///
    /// # Errors
    ///
    /// If the JSON is not an analysis, or is one in another version of the
    /// format. The error is a message fit to show the user.
    pub fn from_json(json: &str) -> Result<Self, String> {
        // Read the version on its own first, so an older file is reported as
        // old rather than as missing whatever fields were added since.
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let versioned: Versioned =
            serde_json::from_str(json).map_err(|e| format!("not a valid analysis: {e}"))?;
        if versioned.version != FORMAT_VERSION {
            return Err(format!(
                "analysis format {} is not the format {FORMAT_VERSION} this build reads; \
                 run the worker again",
                versioned.version
            ));
        }

        let analysis: Self =
            serde_json::from_str(json).map_err(|e| format!("not a valid analysis: {e}"))?;
        if analysis.envelope_rate.is_nan() || analysis.envelope_rate <= 0.0 {
            return Err("analysis has no envelope rate".into());
        }
        Ok(analysis)
    }

    /// The named part, if it is in the song.
    pub fn part(&self, name: &str) -> Option<&Part> {
        self.parts.get(name).filter(|part| part.is_present())
    }

    /// The parts that are in the song, with their names, in name order.
    pub fn present_parts(&self) -> impl Iterator<Item = (&str, &Part)> {
        self.parts
            .iter()
            .filter(|(_, part)| part.is_present())
            .map(|(name, part)| (name.as_str(), part))
    }

    /// Loudness of the named part `time` seconds in. Zero if the part is not
    /// in the song, has no level of its own, or `time` is outside the song.
    pub fn level(&self, part: &str, time: f32) -> f32 {
        self.part(part)
            .map_or(0.0, |part| level_at(&part.level, self.envelope_rate, time))
    }

    /// Where the worker puts the analysis for this audio file: a directory
    /// named after the file's SHA-256, so it follows the content rather than
    /// the name.
    ///
    /// # Errors
    ///
    /// If the audio file cannot be read, or there is no home directory to
    /// keep a cache in.
    pub fn cache_path(audio: &Path) -> io::Result<PathBuf> {
        let mut digest = String::new();
        for byte in Sha256::digest(fs::read(audio)?) {
            // Writing to a string cannot fail.
            let _ = write!(digest, "{byte:02x}");
        }

        let cache = std::env::var_os("XDG_CACHE_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .ok_or_else(|| io::Error::other("neither XDG_CACHE_HOME nor HOME is set"))?;
        Ok(cache.join("karpaoke").join(digest).join("analysis.json"))
    }
}

impl Part {
    /// Whether the part is in the song at all.
    pub fn is_present(&self) -> bool {
        !self.spans.is_empty()
    }

    /// Whether the part is playing at `time`, counting from `early` seconds
    /// before each span to `linger` seconds after it.
    pub fn is_playing(&self, time: f32, early: f32, linger: f32) -> bool {
        // Spans are in order, so the first one that has not yet ended (and
        // lingered) is the only one that can cover `time`.
        let next = self.spans.partition_point(|&(_, end)| end + linger < time);
        self.spans
            .get(next)
            .is_some_and(|&(start, _)| start - early <= time)
    }

    /// The most recent event at or before `time`.
    pub fn event_before(&self, time: f32) -> Option<Event> {
        let after = self.events.partition_point(|event| event.time <= time);
        Some(self.events[after.checked_sub(1)?])
    }

    /// The events after `from` and up to `to`, in time order.
    pub fn events_between(&self, from: f32, to: f32) -> &[Event] {
        let first = self.events.partition_point(|event| event.time <= from);
        let after = self.events.partition_point(|event| event.time <= to);
        &self.events[first..after.max(first)]
    }

    /// The strongest event within `window` seconds either side of `time`.
    pub fn strongest_near(&self, time: f32, window: f32) -> Option<Event> {
        let first = self
            .events
            .partition_point(|event| event.time < time - window);
        self.events[first..]
            .iter()
            .take_while(|event| event.time <= time + window)
            .copied()
            .max_by(|a, b| a.strength.total_cmp(&b.strength))
    }

    /// The event that stands out most within `window` seconds of `time`.
    pub fn most_notable_near(&self, time: f32, window: f32) -> Option<Event> {
        let first = self
            .events
            .partition_point(|event| event.time < time - window);
        self.events[first..]
            .iter()
            .take_while(|event| event.time <= time + window)
            .copied()
            .max_by(|a, b| a.salience.total_cmp(&b.salience))
    }
}

/// The value of a `level` list at `time` seconds, blending between the two
/// nearest values. Zero outside the list.
pub(crate) fn level_at(level: &[f32], rate: f32, time: f32) -> f32 {
    let position = time * rate;
    if position < 0.0 || level.is_empty() {
        return 0.0;
    }
    let index = position as usize;
    let Some(&here) = level.get(index) else {
        return 0.0;
    };
    let next = level.get(index + 1).copied().unwrap_or(here);
    here + (next - here) * (position - index as f32)
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Build an analysis in code, for tests.
    pub struct Song {
        analysis: Analysis,
    }

    impl Song {
        /// `seconds` long, with a beat every half second and four beats to
        /// the bar.
        pub fn new(seconds: u32) -> Self {
            let beats = seconds * 2;
            Self {
                analysis: Analysis {
                    duration: seconds as f32,
                    envelope_rate: 100.0,
                    beats: Beats {
                        times: (0..beats).map(|i| i as f32 * 0.5).collect(),
                        downbeats: (0..beats / 4).map(|i| i as f32 * 2.0).collect(),
                    },
                    parts: BTreeMap::new(),
                },
            }
        }

        /// Add a part that plays at full level over `spans`, with a
        /// full-strength event at each of `events`.
        pub fn part(
            mut self,
            name: &str,
            presence: f32,
            spans: &[(f32, f32)],
            events: &[f32],
        ) -> Self {
            let frames = (self.analysis.duration * 100.0) as usize;
            let level = (0..frames)
                .map(|i| {
                    let time = i as f32 / 100.0;
                    let playing = spans.iter().any(|&(a, b)| a <= time && time < b);
                    if playing { 1.0 } else { 0.0 }
                })
                .collect();
            let events = events
                .iter()
                .map(|&time| Event {
                    time,
                    strength: 1.0,
                    salience: 1.0,
                })
                .collect();
            self.analysis.parts.insert(
                name.into(),
                Part {
                    presence,
                    level,
                    spans: spans.to_vec(),
                    events,
                },
            );
            self
        }

        pub fn build(self) -> Analysis {
            self.analysis
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_blends_between_values_and_is_zero_outside() {
        let level = [0.0, 1.0, 0.5];
        assert_eq!(level_at(&level, 10.0, 0.05), 0.5);
        assert_eq!(level_at(&level, 10.0, 0.1), 1.0);
        assert_eq!(level_at(&level, 10.0, 0.2), 0.5);
        assert_eq!(level_at(&level, 10.0, -1.0), 0.0);
        assert_eq!(level_at(&level, 10.0, 5.0), 0.0);
    }

    #[test]
    fn an_older_format_is_reported_as_old() {
        let json = r#"{"version":2,"duration":1,"envelope_rate":100}"#;
        assert!(Analysis::from_json(json).unwrap_err().contains("format 2"));
    }

    #[test]
    fn reads_what_the_worker_writes() {
        let json = r#"{"version":4,"file":"a.mp3","duration":2.5,"envelope_rate":100,
            "beats":{"times":[0.5,1.0],"downbeats":[0.5]},
            "parts":{
                "vocals":{"presence":0.4,"level":[0.1,0.2],"spans":[[0.25,1.5]],
                    "events":[{"time":0.3,"strength":0.8,"salience":0.9}]},
                "piano":{"presence":0.0,"level":[],"spans":[],"events":[]}}}"#;
        let analysis = Analysis::from_json(json).unwrap();
        assert_eq!(analysis.part("vocals").unwrap().spans, [(0.25, 1.5)]);
        assert_eq!(analysis.part("vocals").unwrap().events[0].salience, 0.9);
        assert_eq!(analysis.beats.downbeats, [0.5]);
        // In the file, but not in the song.
        assert!(analysis.part("piano").is_none());
        assert_eq!(analysis.present_parts().count(), 1);
    }

    #[test]
    fn a_part_plays_from_early_before_a_span_to_linger_after_it() {
        let part = Part {
            spans: vec![(2.0, 4.0), (6.0, 7.0)],
            ..Part::default()
        };
        assert!(!part.is_playing(1.7, 0.25, 0.5));
        assert!(part.is_playing(1.8, 0.25, 0.5));
        assert!(part.is_playing(4.4, 0.25, 0.5));
        assert!(!part.is_playing(5.0, 0.25, 0.5));
        assert!(part.is_playing(6.5, 0.25, 0.5));
        assert!(!part.is_playing(8.0, 0.25, 0.5));
    }

    #[test]
    fn finds_the_strongest_event_near_a_moment() {
        let event = |time, strength| Event {
            time,
            strength,
            salience: 0.0,
        };
        let part = Part {
            events: vec![
                event(0.9, 0.2),
                event(1.02, 0.7),
                event(1.05, 0.4),
                event(1.5, 1.0),
            ],
            ..Part::default()
        };
        assert_eq!(part.strongest_near(1.0, 0.06).unwrap().strength, 0.7);
        assert!(part.strongest_near(1.25, 0.06).is_none());
        assert_eq!(part.event_before(1.03).unwrap().time, 1.02);
        assert!(part.event_before(0.5).is_none());
    }
}
