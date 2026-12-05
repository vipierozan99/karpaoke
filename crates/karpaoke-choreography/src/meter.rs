//! The beats of a song and the bars they make.
//!
//! The beat tracker gives the time of every beat and of every first beat of
//! a bar. This module pairs them up, mends the bars the tracker got wrong,
//! and gives anything in the song its place: which bar, which beat of the
//! bar, and which quarter of the beat.

use crate::analysis::Analysis;

/// How close a downbeat must be to a beat to be that beat, in seconds. The
/// tracker reports both on the same grid, so this only absorbs rounding.
const SAME_BEAT_SECS: f32 = 0.03;
/// Each beat is cut in this many places: sixteenth notes in common time.
pub(crate) const SLOTS_PER_BEAT: usize = 4;
/// The beats in a bar, for a song too short to show its own.
const USUAL_METER: usize = 4;
/// How far, in seconds, the analysis can place a hit from where it belongs
/// on the beat grid.
pub(crate) const GRID_SLACK_SECS: f32 = 0.06;
/// The length of a beat at some point in the song is the middle value of
/// the gaps between this many beats either side, which rides over a beat
/// the tracker put early or late.
const TEMPO_REACH_BEATS: usize = 4;
/// The beat length assumed for a song with too few beats to measure.
const DEFAULT_BEAT_SECS: f32 = 0.5;

/// A beat of the song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    /// Seconds from the start of the song.
    pub time: f32,
    /// Whether this is the first beat of a bar.
    pub downbeat: bool,
}

/// The beats of a song, each with whether it starts a bar.
pub(crate) fn beats_of(analysis: &Analysis) -> Vec<Beat> {
    let downbeats = &analysis.beats.downbeats;
    let mut beats: Vec<Beat> = analysis
        .beats
        .times
        .iter()
        .map(|&time| {
            // Both lists are in time order, so any downbeat near this beat is
            // the first one not well before it.
            let next = downbeats.partition_point(|&d| d < time - SAME_BEAT_SECS);
            let downbeat = downbeats
                .get(next)
                .is_some_and(|&d| d <= time + SAME_BEAT_SECS);
            Beat { time, downbeat }
        })
        .collect();
    mend_bars(&mut beats);
    beats
}

/// Where a hit falls: its bar, and its place in the bar counted in
/// quarters of a beat from the first beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub(crate) bar: usize,
    pub(crate) slot: usize,
}

/// A bar: the number of its first beat, and how many beats it has.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bar {
    pub(crate) first_beat: usize,
    pub(crate) beats: usize,
}

/// The beats of the song gathered into bars.
pub(crate) struct Grid<'a> {
    beats: &'a [Beat],
    pub(crate) bars: Vec<Bar>,
    /// The bar each beat is in. None before the first bar starts.
    bar_of_beat: Vec<Option<usize>>,
    /// Beats in most bars of the song.
    meter: usize,
}

impl<'a> Grid<'a> {
    pub(crate) fn new(beats: &'a [Beat]) -> Self {
        let starts: Vec<usize> = (0..beats.len()).filter(|&i| beats[i].downbeat).collect();
        let bars: Vec<Bar> = starts
            .iter()
            .enumerate()
            .map(|(bar, &first_beat)| Bar {
                first_beat,
                beats: starts.get(bar + 1).copied().unwrap_or(beats.len()) - first_beat,
            })
            .collect();
        let mut bar_of_beat = vec![None; beats.len()];
        for (number, bar) in bars.iter().enumerate() {
            bar_of_beat[bar.first_beat..bar.first_beat + bar.beats].fill(Some(number));
        }
        // The commonest length; the shorter of two equally common ones.
        let lengths: Vec<usize> = bars.iter().map(|bar| bar.beats).collect();
        let meter = usual_length(&lengths);
        Self {
            beats,
            bars,
            bar_of_beat,
            meter,
        }
    }

    /// When each bar starts, in seconds.
    pub(crate) fn bar_starts(&self) -> Vec<f32> {
        self.bars
            .iter()
            .map(|bar| self.beats[bar.first_beat].time)
            .collect()
    }

    /// Places in a bar of the usual length.
    pub(crate) fn slots(&self) -> usize {
        self.meter * SLOTS_PER_BEAT
    }

    /// Whether the bar has the usual number of beats. One that does not is
    /// either a real change of metre or a slip of the beat tracker; either
    /// way it has no place in a pattern.
    pub(crate) fn is_regular(&self, bar: usize) -> bool {
        self.bars[bar].beats == self.meter
    }

    /// The length of a beat around `time`, in seconds.
    pub(crate) fn beat_secs(&self, time: f32) -> f32 {
        let here = self.beats.partition_point(|beat| beat.time <= time);
        let from = here.saturating_sub(TEMPO_REACH_BEATS + 1);
        let to = (here + TEMPO_REACH_BEATS).min(self.beats.len());
        let mut gaps: Vec<f32> = self.beats[from..to]
            .windows(2)
            .map(|pair| pair[1].time - pair[0].time)
            .collect();
        gaps.sort_by(f32::total_cmp);
        gaps.get(gaps.len() / 2)
            .copied()
            .unwrap_or(DEFAULT_BEAT_SECS)
    }

    /// Where a hit at `time` falls, snapped to the nearest quarter of a
    /// beat. None outside the bars.
    pub(crate) fn place(&self, time: f32) -> Option<Place> {
        let after = self
            .beats
            .partition_point(|beat| beat.time <= time + GRID_SLACK_SECS);
        let mut beat = after.checked_sub(1)?;
        let start = self.beats[beat].time;
        let length = match self.beats.get(beat + 1) {
            Some(next) => next.time - start,
            None => self.beat_secs(time),
        };
        let into = ((time - start) / length.max(f32::EPSILON)).max(0.0);
        let mut quarter = (into * SLOTS_PER_BEAT as f32).round() as usize;
        if quarter >= SLOTS_PER_BEAT {
            // Nearer the next beat than this one.
            beat += 1;
            quarter = 0;
        }
        let bar = (*self.bar_of_beat.get(beat)?)?;
        Some(Place {
            bar,
            slot: (beat - self.bars[bar].first_beat) * SLOTS_PER_BEAT + quarter,
        })
    }

    /// How much weight a place in the bar carries, from 0 for the first
    /// beat down to 4 for a quarter of a beat.
    pub(crate) fn level(&self, slot: usize) -> u8 {
        let half_bar = self.slots() / 2;
        if slot == 0 {
            0
        } else if self.meter.is_multiple_of(2) && slot == half_bar {
            1
        } else if slot.is_multiple_of(SLOTS_PER_BEAT) {
            2
        } else if slot.is_multiple_of(SLOTS_PER_BEAT / 2) {
            3
        } else {
            4
        }
    }
}

/// The commonest of the bar lengths, in beats; the shorter of two equally
/// common ones.
fn usual_length(lengths: &[usize]) -> usize {
    (1..=12)
        .max_by_key(|&length| {
            let count = lengths.iter().filter(|&&beats| beats == length).count();
            (count, std::cmp::Reverse(length))
        })
        .filter(|length| lengths.contains(length))
        .unwrap_or(USUAL_METER)
}

/// Put back together the bars the beat tracker cut in two.
///
/// Where it is unsure which beat starts the bar it sometimes marks both, and
/// a bar of four comes out as a bar of one and a bar of three. Neighbouring
/// short bars that together make exactly one bar of the usual length are
/// that bar: the first keeps its mark and the rest lose theirs.
fn mend_bars(beats: &mut [Beat]) {
    let starts: Vec<usize> = (0..beats.len()).filter(|&i| beats[i].downbeat).collect();
    let length = |bar: usize| starts.get(bar + 1).copied().unwrap_or(beats.len()) - starts[bar];
    let lengths: Vec<usize> = (0..starts.len()).map(length).collect();
    let meter = usual_length(&lengths);
    let mut bar = 0;
    while bar < starts.len() {
        let mut total = lengths[bar];
        let mut last = bar;
        while total < meter && lengths.get(last + 1).is_some_and(|&next| next < meter) {
            last += 1;
            total += lengths[last];
        }
        if total == meter {
            for &start in &starts[bar + 1..=last] {
                beats[start].downbeat = false;
            }
            bar = last;
        }
        bar += 1;
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::Beat;

    /// Two beats a second, four to the bar, so a bar every two seconds.
    pub(crate) fn beats(seconds: u32) -> Vec<Beat> {
        beats_every(seconds, 0.5)
    }

    /// A beat every `beat_secs` for `seconds`, four to the bar.
    pub(crate) fn beats_every(seconds: u32, beat_secs: f32) -> Vec<Beat> {
        let count = (seconds as f32 / beat_secs) as usize;
        (0..count)
            .map(|i| Beat {
                time: i as f32 * beat_secs,
                downbeat: i % 4 == 0,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::beats;
    use super::*;

    #[test]
    fn a_hit_is_given_its_place_in_the_bar() {
        let beats = beats(8);
        let grid = Grid::new(&beats);
        assert_eq!(grid.meter, 4);
        assert_eq!(grid.place(2.0), Some(Place { bar: 1, slot: 0 }));
        // The "and" of the third beat of the first bar.
        assert_eq!(grid.place(1.25), Some(Place { bar: 0, slot: 10 }));
        // A little early or late is still the same place.
        assert_eq!(grid.place(1.97), Some(Place { bar: 1, slot: 0 }));
        assert_eq!(grid.place(2.04), Some(Place { bar: 1, slot: 0 }));
    }

    #[test]
    fn the_beat_is_measured_around_a_moment_and_rides_over_a_stray_one() {
        let mut beats = beats(10);
        assert_eq!(Grid::new(&beats).beat_secs(5.0), 0.5);
        // One beat tracked late.
        beats[10].time += 0.2;
        assert_eq!(Grid::new(&beats).beat_secs(5.0), 0.5);
    }

    #[test]
    fn a_bar_the_tracker_cut_in_two_is_put_back_together() {
        let mut beats = beats(16);
        // A second mark one beat into the third bar and two beats into the
        // fifth.
        beats[9].downbeat = true;
        beats[18].downbeat = true;
        // And a real bar of three: nothing next to it to make it whole.
        beats.remove(27);
        mend_bars(&mut beats);
        let marked: Vec<usize> = (0..beats.len()).filter(|&i| beats[i].downbeat).collect();
        assert_eq!(marked, [0, 4, 8, 12, 16, 20, 24, 27]);
    }
}
