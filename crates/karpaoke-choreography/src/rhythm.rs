//! Reading the drums as rhythm, not as a list of loud moments.
//!
//! The analysis gives every drum hit a time and a loudness. Taken one by
//! one those are shaky: the same kick is a little louder in one bar and a
//! little softer in the next. Read against the beat they are steady, and
//! this module reads them that way:
//!
//! - **The grid.** Every hit is given its place in its bar: which beat, and
//!   which quarter of the beat.
//! - **The groove.** Most drumming repeats a pattern bar after bar. A place
//!   in the bar that is hit in most of the bars around belongs to the
//!   groove, and a hit there counts however soft it came out.
//! - **Departures.** A hit outside the groove has to stand out to count.
//!   Several in one bar are a fill. A few hits after a rest bring the drums
//!   in. Both are played big, and after an entry the fish hold still for a
//!   moment so it stands on its own.
//! - **Metric weight.** A move is sized by where its hit falls in the bar:
//!   the first beat most, then the middle of the bar, the other beats, the
//!   half beats and the quarters.
//! - **Phrases.** Bars come in phrases, mostly of four, found from where the
//!   song changes. The fill comes in a phrase's last bar, so there a hit
//!   outside the groove needs to stand out less.

use crate::analysis::{Analysis, Event};
use crate::choreographer::Beat;
use crate::phrase;

/// The drums told apart by the analysis, and the joint each one moves.
const TAIL_DRUM: &str = "kick";
const HEAD_DRUM: &str = "snare";
/// What stands in for them in a song where the analysis could not tell the
/// drums apart.
const WHOLE_DRUMS: &str = "drums";

/// Each beat is cut in this many places: sixteenth notes in common time.
const SLOTS_PER_BEAT: usize = 4;
/// The beats in a bar, for a song too short to show its own.
const USUAL_METER: usize = 4;
/// A bar's groove is read from this many bars before it, or this many after.
const GROOVE_REACH_BARS: usize = 4;
/// With fewer bars than this to go by, nothing is called a groove.
const GROOVE_MIN_BARS: usize = 3;
/// A place in the bar belongs to the groove when it is hit in at least this
/// share of the bars around.
const GROOVE_SHARE: f32 = 0.6;
/// In the last bar of a phrase a hit outside the groove counts at this
/// share of the usual salience.
const PHRASE_END_EASE: f32 = 0.75;
/// This many hits outside the groove in one bar make a fill.
const FILL_HITS: usize = 2;
/// A kick and a snare this close together, in seconds, are one hit that the
/// analysis heard in both.
const SAME_HIT_SECS: f32 = 0.03;

/// The drums have rested when they go this many beats with no hit that
/// counts: a bar of common time. The hits that follow bring them back in.
const ENTRY_REST_BEATS: f32 = 4.0;
/// The second hit of a group that brings the drums in follows the first
/// within this many beats. Later than that, the first hit came in alone.
const ENTRY_GAP_BEATS: f32 = 1.5;
/// The group goes on while its hits stay about as close together as the
/// first two: no gap more than this many times theirs. A wider gap is where
/// the group ends and the groove begins.
const ENTRY_GAP_GROWTH: f32 = 1.5;
/// Hits that go on for more than this many beats are the groove starting,
/// not a few hits to bring it in.
const ENTRY_MAX_BEATS: f32 = 3.0;
/// How far, in seconds, the analysis can place a hit from where it belongs
/// on the beat grid.
const GRID_SLACK_SECS: f32 = 0.06;
/// The length of a beat at some point in the song is the middle value of
/// the gaps between this many beats either side, which rides over a beat
/// the tracker put early or late.
const TEMPO_REACH_BEATS: usize = 4;
/// The beat length assumed for a song with too few beats to measure.
const DEFAULT_BEAT_SECS: f32 = 0.5;

/// The settings a reading depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feel {
    /// A hit outside the groove counts if it is at least this notable.
    pub hit_salience: f32,
    /// How big the move is for a hit in the weakest place in the bar, as a
    /// fraction of one on the first beat.
    pub soft_hit: f32,
    /// How many beats the fish hold still after the hits that bring the
    /// drums in.
    pub entry_breath: f32,
}

/// What a drum hit is to the dance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HitKind {
    /// Part of the pattern the drums are repeating.
    Groove,
    /// Outside the pattern, and notable enough to play anyway: a fill, a
    /// pickup, a kick thrown in.
    Extra,
    /// Not played: too soft outside the pattern, the same hit heard on
    /// another drum, or in the stillness after the drums come in.
    Dropped,
}

/// One drum hit, read against the beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Seconds from the start of the song.
    pub time: f32,
    /// How big the move for it is, from its place in the bar: up to 1.0.
    pub size: f32,
    /// Whether it is played as big as the joint goes: part of a fill, or of
    /// the hits that bring the drums in.
    pub accent: bool,
    /// Its number among the played hits of its fill, counting every drum,
    /// from 0. None for a hit that is not part of a fill.
    pub fill: Option<usize>,
    pub kind: HitKind,
    /// How hard the analysis heard it, used to choose between a kick and a
    /// snare that are the same hit.
    strength: f32,
}

impl Hit {
    pub fn is_played(&self) -> bool {
        self.kind != HitKind::Dropped
    }
}

/// The drums of a song, read as rhythm.
#[derive(Default)]
pub struct Rhythm {
    /// When each phrase of the song starts, in seconds, in order.
    phrases: Vec<f32>,
    /// Every hit of each drum that was read, by the drum's name.
    drums: Vec<(&'static str, Vec<Hit>)>,
    /// Which of `drums` the tail and the head follow.
    tail: Option<usize>,
    head: Option<usize>,
}

impl Rhythm {
    pub fn read(analysis: &Analysis, beats: &[Beat], feel: Feel) -> Self {
        let present = |name: &'static str| Some((name, analysis.part(name)?));
        let mut parts: Vec<_> = [TAIL_DRUM, HEAD_DRUM]
            .into_iter()
            .filter_map(present)
            .collect();
        if parts.is_empty() {
            parts.extend(present(WHOLE_DRUMS));
        }

        let grid = Grid::new(beats);
        let places: Vec<Vec<Option<Place>>> = parts
            .iter()
            .map(|(_, part)| part.events.iter().map(|hit| grid.place(hit.time)).collect())
            .collect();
        // A bar the drums play in, as against one they rest through.
        let mut active = vec![false; grid.bars.len()];
        for place in places.iter().flatten().flatten() {
            active[place.bar] = true;
        }
        let bar_starts: Vec<f32> = grid
            .bars
            .iter()
            .map(|bar| beats[bar.first_beat].time)
            .collect();
        let phrase_starts = phrase::find(analysis, &bar_starts);
        // The last bar of each phrase: the one before the next begins.
        let mut phrase_ends = vec![false; grid.bars.len()];
        for &start in phrase_starts.iter().skip(1) {
            phrase_ends[start - 1] = true;
        }
        if let Some(last) = phrase_ends.last_mut() {
            *last = true;
        }
        // A fill is played over a groove that is already going. In a bar the
        // drums come into from a rest, a soft hit is not one.
        for bar in 0..phrase_ends.len() {
            phrase_ends[bar] &= bar > 0 && active[bar - 1];
        }

        let mut drums: Vec<(&'static str, Vec<Hit>)> = parts
            .iter()
            .zip(&places)
            .map(|((name, part), places)| {
                let groove = Groove::find(&grid, &active, places);
                let hits = part
                    .events
                    .iter()
                    .zip(places)
                    .map(|(event, place)| {
                        read_hit(event, *place, &grid, &groove, &phrase_ends, feel)
                    })
                    .collect();
                (*name, hits)
            })
            .collect();

        mark_fills(&mut drums, &places, grid.bars.len());
        if let [(_, first), (_, second)] = drums.as_mut_slice() {
            drop_doubles(first, second);
        }
        hold_after_entries(&mut drums, &grid, feel.entry_breath);
        number_fills(&mut drums, &places);

        let named = |name: &str| drums.iter().position(|(drum, _)| *drum == name);
        // The whole drums, when that is all there is, are the tail's.
        let tail = named(TAIL_DRUM).or_else(|| named(WHOLE_DRUMS));
        let head = named(HEAD_DRUM);
        Self {
            phrases: phrase_starts.iter().map(|&bar| bar_starts[bar]).collect(),
            drums,
            tail,
            head,
        }
    }

    /// When each phrase of the song starts, in seconds, in order. A song
    /// has phrases whether or not it has drums.
    pub fn phrases(&self) -> &[f32] {
        &self.phrases
    }

    /// Every hit of the named drum, played or not, in time order. Empty for
    /// a drum the dance does not follow.
    pub fn hits(&self, drum: &str) -> &[Hit] {
        self.drums
            .iter()
            .find(|(name, _)| *name == drum)
            .map_or(&[], |(_, hits)| hits.as_slice())
    }

    /// The hits the tail follows, if the song has drums for it.
    pub fn tail(&self) -> Option<&[Hit]> {
        self.tail.map(|drum| self.drums[drum].1.as_slice())
    }

    /// The hits the head follows, if the song has a snare.
    pub fn head(&self) -> Option<&[Hit]> {
        self.head.map(|drum| self.drums[drum].1.as_slice())
    }

    /// The name of each drum that was read, in the order kick, snare.
    pub fn drums(&self) -> impl Iterator<Item = &'static str> {
        self.drums.iter().map(|(name, _)| *name)
    }
}

/// Where a hit falls: its bar, and its place in the bar counted in
/// quarters of a beat from the first beat.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    bar: usize,
    slot: usize,
}

/// A bar: the number of its first beat, and how many beats it has.
#[derive(Clone, Copy, Debug)]
struct Bar {
    first_beat: usize,
    beats: usize,
}

/// The beats of the song gathered into bars.
struct Grid<'a> {
    beats: &'a [Beat],
    bars: Vec<Bar>,
    /// The bar each beat is in. None before the first bar starts.
    bar_of_beat: Vec<Option<usize>>,
    /// Beats in most bars of the song.
    meter: usize,
}

impl<'a> Grid<'a> {
    fn new(beats: &'a [Beat]) -> Self {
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

    /// Places in a bar of the usual length.
    fn slots(&self) -> usize {
        self.meter * SLOTS_PER_BEAT
    }

    /// Whether the bar has the usual number of beats. One that does not is
    /// either a real change of metre or a slip of the beat tracker; either
    /// way it has no place in a pattern.
    fn is_regular(&self, bar: usize) -> bool {
        self.bars[bar].beats == self.meter
    }

    /// The length of a beat around `time`, in seconds.
    fn beat_secs(&self, time: f32) -> f32 {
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
    fn place(&self, time: f32) -> Option<Place> {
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
    fn level(&self, slot: usize) -> u8 {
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
pub(crate) fn mend_bars(beats: &mut [Beat]) {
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

/// The pattern one drum repeats, bar by bar.
struct Groove {
    /// For each bar, whether each place in it belongs to the pattern.
    bars: Vec<Vec<bool>>,
}

impl Groove {
    fn find(grid: &Grid, active: &[bool], places: &[Option<Place>]) -> Self {
        let slots = grid.slots();
        // The places each bar is hit in.
        let mut hit = vec![vec![false; slots]; grid.bars.len()];
        for place in places.iter().flatten() {
            if place.slot < slots && grid.is_regular(place.bar) {
                hit[place.bar][place.slot] = true;
            }
        }
        let counted = |bar: usize| active[bar] && grid.is_regular(bar);
        // Whether the place is hit in most of the counted bars of a range.
        let usual = |range: std::ops::RangeInclusive<usize>, slot: usize| {
            let bars: Vec<usize> = range.filter(|&bar| counted(bar)).collect();
            let with = bars.iter().filter(|&&bar| hit[bar][slot]).count();
            bars.len() >= GROOVE_MIN_BARS && with as f32 >= GROOVE_SHARE * bars.len() as f32
        };
        let last = grid.bars.len().saturating_sub(1);
        let bars = (0..grid.bars.len())
            .map(|bar| {
                if !counted(bar) {
                    return vec![false; slots];
                }
                // The bars leading up to this one, or the bars it leads
                // into: a section's first bar already plays its pattern,
                // and its last bar still does.
                let before = bar.saturating_sub(GROOVE_REACH_BARS)..=bar;
                let after = bar..=(bar + GROOVE_REACH_BARS).min(last);
                (0..slots)
                    .map(|slot| usual(before.clone(), slot) || usual(after.clone(), slot))
                    .collect()
            })
            .collect();
        Self { bars }
    }

    fn has(&self, place: Place) -> bool {
        self.bars
            .get(place.bar)
            .and_then(|bar| bar.get(place.slot))
            .copied()
            .unwrap_or(false)
    }
}

fn read_hit(
    event: &Event,
    place: Option<Place>,
    grid: &Grid,
    groove: &Groove,
    phrase_ends: &[bool],
    feel: Feel,
) -> Hit {
    // Off the grid, a hit carries the least weight.
    let level = place
        .filter(|place| grid.is_regular(place.bar))
        .map_or(4, |place| grid.level(place.slot));
    let needed = match place {
        Some(place) if phrase_ends[place.bar] => feel.hit_salience * PHRASE_END_EASE,
        _ => feel.hit_salience,
    };
    let kind = if place.is_some_and(|place| groove.has(place)) {
        HitKind::Groove
    } else if event.salience >= needed {
        HitKind::Extra
    } else {
        HitKind::Dropped
    };
    Hit {
        time: event.time,
        size: 1.0 - (1.0 - feel.soft_hit) * f32::from(level) / 4.0,
        accent: false,
        fill: None,
        kind,
        strength: event.strength,
    }
}

/// Play the hits of a fill big: the hits outside the groove in any bar
/// that has several of them, counting every drum.
fn mark_fills(
    drums: &mut [(&'static str, Vec<Hit>)],
    places: &[Vec<Option<Place>>],
    bar_count: usize,
) {
    let extras = |drums: &[(&'static str, Vec<Hit>)]| {
        let mut bars = vec![0; bar_count];
        for ((_, hits), places) in drums.iter().zip(places) {
            for (hit, place) in hits.iter().zip(places) {
                if let (HitKind::Extra, Some(place)) = (hit.kind, place) {
                    bars[place.bar] += 1;
                }
            }
        }
        bars
    };
    let per_bar = extras(drums);
    for ((_, hits), places) in drums.iter_mut().zip(places) {
        for (hit, place) in hits.iter_mut().zip(places) {
            if let (HitKind::Extra, Some(place)) = (hit.kind, place)
                && per_bar[place.bar] >= FILL_HITS
            {
                hit.accent = true;
                // Numbered once it is known which hits are played.
                hit.fill = Some(0);
            }
        }
    }
}

/// Where a kick and a snare fall together they are one hit that the
/// analysis heard in both drums. Keep it on the drum whose groove it
/// belongs to, or failing that the drum that heard it harder.
fn drop_doubles(first: &mut [Hit], second: &mut [Hit]) {
    let mut next = 0;
    for a in first.iter_mut().filter(|hit| hit.is_played()) {
        while next < second.len() && second[next].time < a.time - SAME_HIT_SECS {
            next += 1;
        }
        let Some(b) = second[next..]
            .iter_mut()
            .take_while(|b| b.time <= a.time + SAME_HIT_SECS)
            .find(|b| b.is_played())
        else {
            continue;
        };
        let in_groove = |hit: &Hit| hit.kind == HitKind::Groove;
        let keep_first = match (in_groove(a), in_groove(b)) {
            (true, false) => true,
            (false, true) => false,
            _ => a.strength >= b.strength,
        };
        if keep_first {
            b.kind = HitKind::Dropped;
        } else {
            a.kind = HitKind::Dropped;
        }
    }
}

/// Play the hits that bring the drums in big, and drop the hits of the
/// `breath` beats after them, so the entry stands on its own.
fn hold_after_entries(drums: &mut [(&'static str, Vec<Hit>)], grid: &Grid, breath: f32) {
    let mut played: Vec<f32> = drums
        .iter()
        .flat_map(|(_, hits)| hits)
        .filter(|hit| hit.is_played())
        .map(|hit| hit.time)
        .collect();
    played.sort_by(f32::total_cmp);
    let entries = find_entries(&played, breath, |time| grid.beat_secs(time));
    for hit in drums.iter_mut().flat_map(|(_, hits)| hits) {
        if !hit.is_played() {
            continue;
        }
        for entry in &entries {
            if entry.first <= hit.time && hit.time <= entry.last {
                // An entry is everybody's, not a fill to pass around.
                hit.accent = true;
                hit.fill = None;
            }
            // A hit due right as the stillness ends is played.
            if entry.last < hit.time && hit.time < entry.still_until - GRID_SLACK_SECS {
                hit.kind = HitKind::Dropped;
            }
        }
    }
}

/// Number the played hits of each bar's fill in time order, across the
/// drums.
fn number_fills(drums: &mut [(&'static str, Vec<Hit>)], places: &[Vec<Option<Place>>]) {
    let mut fills: Vec<(usize, f32, &mut Hit)> = Vec::new();
    for ((_, hits), places) in drums.iter_mut().zip(places) {
        for (hit, place) in hits.iter_mut().zip(places) {
            match place {
                Some(place) if hit.fill.is_some() && hit.is_played() => {
                    fills.push((place.bar, hit.time, hit));
                }
                _ => hit.fill = None,
            }
        }
    }
    fills.sort_by(|a, b| {
        (a.0, a.1)
            .partial_cmp(&(b.0, b.1))
            .expect("times are numbers")
    });
    let mut number = 0;
    let mut bar = None;
    for (in_bar, _, hit) in fills {
        if bar != Some(in_bar) {
            bar = Some(in_bar);
            number = 0;
        }
        hit.fill = Some(number);
        number += 1;
    }
}

/// A short group of hits that brings the drums in after a rest.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    /// The times of its first and last hits.
    first: f32,
    last: f32,
    /// When the stillness after it ends.
    still_until: f32,
}

/// Find the entries among `hits`, the times of every played hit in order.
/// Each is followed by `breath` beats of stillness, and `beat_secs` gives
/// the length of a beat at a time in the song.
fn find_entries(hits: &[f32], breath: f32, beat_secs: impl Fn(f32) -> f32) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut i = 0;
    while i < hits.len() {
        let beat = beat_secs(hits[i]);
        let rested = i == 0 || hits[i] - hits[i - 1] >= ENTRY_REST_BEATS * beat;
        if !rested {
            i += 1;
            continue;
        }
        // The hits that follow at the pace the first two set.
        let gap = |from: usize| hits.get(from + 1).map(|next| next - hits[from]);
        let pace = gap(i).filter(|&first| first < ENTRY_GAP_BEATS * beat);
        let mut last = i;
        while let (Some(pace), Some(next)) = (pace, gap(last))
            && next <= pace * ENTRY_GAP_GROWTH
        {
            last += 1;
        }
        if hits[last] - hits[i] <= ENTRY_MAX_BEATS * beat {
            entries.push(Entry {
                first: hits[i],
                last: hits[last],
                still_until: hits[last] + breath.max(0.0) * beat,
            });
        }
        i = last + 1;
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::testing::Song;

    const FEEL: Feel = Feel {
        hit_salience: 0.3,
        soft_hit: 0.6,
        entry_breath: 2.0,
    };

    /// Two beats a second, four to the bar, so a bar every two seconds.
    fn beats(seconds: u32) -> Vec<Beat> {
        (0..seconds * 2)
            .map(|i| Beat {
                time: i as f32 * 0.5,
                downbeat: i % 4 == 0,
            })
            .collect()
    }

    /// The times of a drum pattern, given as places in the bar counted in
    /// beats, repeated over `bars` bars from bar `first`.
    fn pattern(places: &[f32], first: u32, bars: u32) -> Vec<f32> {
        (first..first + bars)
            .flat_map(|bar| places.iter().map(move |beat| bar as f32 * 2.0 + beat * 0.5))
            .collect()
    }

    /// A song of `seconds` with the given kick and snare hits. `soft` lists
    /// the times of hits the analysis heard only faintly.
    fn read(seconds: u32, kick: &[f32], snare: &[f32], soft: &[f32]) -> Rhythm {
        let mut song = Song::new(seconds)
            .part("kick", 0.4, &[(0.0, seconds as f32)], kick)
            .part("snare", 0.4, &[(0.0, seconds as f32)], snare)
            .build();
        for part in song.parts.values_mut() {
            for hit in &mut part.events {
                if soft.contains(&hit.time) {
                    hit.salience = 0.1;
                    hit.strength = 0.1;
                }
            }
        }
        Rhythm::read(&song, &beats(seconds), FEEL)
    }

    fn at(hits: &[Hit], time: f32) -> Hit {
        *hits
            .iter()
            .find(|hit| (hit.time - time).abs() < 0.001)
            .expect("a hit at that time")
    }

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
    fn a_soft_hit_in_the_groove_is_played_and_one_outside_it_is_not() {
        // Kick on beats one and three for eight bars, heard faintly in the
        // fourth bar. One more faint kick, in a place nothing else is.
        let mut kick = pattern(&[0.0, 2.0], 0, 8);
        kick.push(6.0 + 0.75);
        kick.sort_by(f32::total_cmp);
        let rhythm = read(16, &kick, &pattern(&[1.0, 3.0], 0, 8), &[6.0, 7.0, 6.75]);
        let tail = rhythm.tail().unwrap();
        assert_eq!(at(tail, 6.0).kind, HitKind::Groove);
        assert_eq!(at(tail, 7.0).kind, HitKind::Groove);
        assert_eq!(at(tail, 6.75).kind, HitKind::Dropped);
        // The same place in every bar gives the same move, soft or not.
        assert_eq!(at(tail, 6.0).size, at(tail, 8.0).size);
    }

    #[test]
    fn a_move_is_sized_by_its_place_in_the_bar() {
        // A kick on every half beat.
        let kick: Vec<f32> = (0..64).map(|i| i as f32 * 0.25).collect();
        let rhythm = read(16, &kick, &[], &[]);
        let tail = rhythm.tail().unwrap();
        let size = |time| at(tail, time).size;
        // First beat, middle of the bar, another beat, a half beat.
        assert_eq!(size(8.0), 1.0);
        assert!(size(8.0) > size(9.0));
        assert!(size(9.0) > size(8.5));
        assert!(size(8.5) > size(8.25));
        assert!((size(8.25) - 0.7).abs() < 1e-6);
    }

    #[test]
    fn a_new_section_plays_its_own_groove_from_its_first_bar() {
        // Four bars with the kick on one and three, then four with it on
        // one and the "and" of two.
        let mut kick = pattern(&[0.0, 2.0], 0, 4);
        kick.extend(pattern(&[0.0, 1.5], 4, 4));
        let rhythm = read(16, &kick, &pattern(&[1.0, 3.0], 0, 8), &kick.clone());
        let tail = rhythm.tail().unwrap();
        // Every hit is faint, so only the groove can have let them through.
        assert!(tail.iter().all(|hit| hit.kind == HitKind::Groove));
    }

    #[test]
    fn several_hits_outside_the_groove_in_a_bar_are_a_fill() {
        // A plain backbeat, and in the eighth bar three extra snare hits.
        let mut snare = pattern(&[1.0, 3.0], 0, 8);
        snare.extend([15.125, 15.25, 15.375]);
        snare.sort_by(f32::total_cmp);
        let rhythm = read(16, &pattern(&[0.0, 2.0], 0, 8), &snare, &[]);
        let head = rhythm.head().unwrap();
        for (number, time) in [15.125, 15.25, 15.375].into_iter().enumerate() {
            assert_eq!(at(head, time).kind, HitKind::Extra);
            assert!(at(head, time).accent);
            assert_eq!(at(head, time).fill, Some(number));
        }
        assert_eq!(at(head, 14.5).kind, HitKind::Groove);
        assert!(!at(head, 14.5).accent);
    }

    #[test]
    fn the_last_bar_of_a_phrase_lets_a_softer_hit_through() {
        // One extra snare hit in the third bar and one in the fourth, both
        // just under what a hit outside the groove needs.
        let mut snare = pattern(&[1.0, 3.0], 0, 8);
        snare.extend([4.0 + 1.75, 6.0 + 1.75]);
        snare.sort_by(f32::total_cmp);
        let mut song = Song::new(16)
            .part("kick", 0.4, &[(0.0, 16.0)], &pattern(&[0.0, 2.0], 0, 8))
            .part("snare", 0.4, &[(0.0, 16.0)], &snare)
            .build();
        for hit in &mut song.parts.get_mut("snare").unwrap().events {
            if hit.time == 5.75 || hit.time == 7.75 {
                hit.salience = 0.25;
            }
        }
        let rhythm = Rhythm::read(&song, &beats(16), FEEL);
        let head = rhythm.head().unwrap();
        assert_eq!(at(head, 5.75).kind, HitKind::Dropped);
        assert_eq!(at(head, 7.75).kind, HitKind::Extra);
    }

    #[test]
    fn a_hit_heard_on_both_drums_is_one_hit() {
        // The snare's backbeat also shows up in the kick.
        let kick: Vec<f32> = pattern(&[0.0, 1.0, 2.0], 0, 8);
        let rhythm = read(16, &kick, &pattern(&[1.0, 3.0], 0, 8), &[]);
        let (tail, head) = (rhythm.tail().unwrap(), rhythm.head().unwrap());
        // Both are in their drum's groove; equally hard, the tail's drum
        // keeps it.
        assert_ne!(at(tail, 8.5).is_played(), at(head, 8.5).is_played());
        assert!(at(tail, 8.0).is_played());
        assert!(at(head, 9.5).is_played());
    }

    #[test]
    fn a_groove_that_starts_straight_away_gets_no_stillness() {
        // Two beats a second, and two beats of stillness.
        let entries = |hits: &[f32]| find_entries(hits, 2.0, |_| 0.5);
        let still = |hits: &[f32]| -> Vec<(f32, f32)> {
            entries(hits)
                .iter()
                .map(|entry| (entry.last, entry.still_until))
                .collect()
        };
        // After a rest the drums come in with hits every 0.3 s and keep
        // going: that is the groove, not a few hits to bring it in.
        let hits: Vec<f32> = (0..20).map(|i| 3.0 + i as f32 * 0.3).collect();
        assert_eq!(still(&hits), []);
        // Two quick hits and then the groove at a slower pace are.
        assert_eq!(still(&[3.0, 3.25, 3.7, 4.2]), [(3.25, 4.25)]);
        // So are two hits a beat apart with nothing after them: both belong
        // to the entry, and the stillness starts after the second.
        assert_eq!(still(&[3.0, 3.5, 7.0, 7.5]), [(3.5, 4.5), (7.5, 8.5)]);
        // And a hit that comes in alone.
        assert_eq!(still(&[3.0, 4.0, 4.5, 5.0, 5.5, 6.0]), [(3.0, 4.0)]);
    }

    #[test]
    fn everything_about_an_entry_scales_with_the_tempo() {
        // The same figure at half the speed gets the same answer, with
        // every time doubled.
        let fast = find_entries(&[3.0, 3.5, 7.0, 7.5], 2.0, |_| 0.5);
        let slow = find_entries(&[6.0, 7.0, 14.0, 15.0], 2.0, |_| 1.0);
        assert_eq!(fast[0].still_until, 4.5);
        assert_eq!(slow[0].still_until, 9.0);
        assert_eq!(fast.len(), slow.len());
    }

    #[test]
    fn the_hits_that_bring_the_drums_in_are_big_and_then_the_fish_hold_still() {
        // Two snare hits a quarter of a second apart at 4 s, then the
        // groove from 5 s.
        let mut snare = vec![4.0, 4.25, 5.5];
        snare.extend(pattern(&[1.0, 3.0], 3, 5));
        let mut kick = vec![5.0];
        kick.extend(pattern(&[0.0, 2.0], 3, 5));
        let rhythm = read(16, &kick, &snare, &[]);
        let (tail, head) = (rhythm.tail().unwrap(), rhythm.head().unwrap());
        assert!(at(head, 4.0).accent && at(head, 4.25).accent);
        assert_eq!(at(head, 4.0).fill, None);
        // The kick at 5.0 s falls in the stillness; the snare at 5.5 s is
        // where the groove is picked up.
        assert_eq!(at(tail, 5.0).kind, HitKind::Dropped);
        assert!(at(head, 5.5).is_played());
        assert!(!at(head, 5.5).accent);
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

    #[test]
    fn a_song_with_whole_drums_only_gives_them_to_the_tail() {
        let song = Song::new(8)
            .part("drums", 0.4, &[(0.0, 8.0)], &[1.0, 2.0])
            .build();
        let rhythm = Rhythm::read(&song, &beats(8), FEEL);
        assert_eq!(rhythm.tail().map(<[Hit]>::len), Some(2));
        assert!(rhythm.head().is_none());
    }
}
