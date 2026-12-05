//! Where each joint of each fish should be at each moment of a song.
//!
//! Every fish has a role: the voices it sings, in order of preference. One
//! fish sings the lead and the others the backing voices. While its voice is
//! heard a fish sings: head out, mouth following the voice. The rest of the
//! time it dances, and every fish dances the same way.
//!
//! The drums move the bodies, hit by hit: a kick flaps the tail and a snare
//! nods the head. Which hits count, and how big each move is, comes from
//! reading the drums as rhythm (see [`crate::rhythm`]): the groove they
//! repeat, the fills and entries that depart from it, and where in the bar
//! each hit falls. Snare hits too close together for the head to follow are
//! shared out, head then tail then head. Nothing moves just to keep time, so
//! when the drums stop the fish are still. One hit is one move: a highlight
//! of the song makes the move for its hit bigger, it does not add another.
//! Only a song with no drums at all falls back on the beat.
//!
//! One singing fish has the spotlight and turns all the way out; the others
//! turn part way.
//!
//! The dancing is sized by the section of the song it is in: each phrase has
//! an intensity, how full the band is in it against the song's fullest
//! phrases, and the moves shrink with it as far as the style says. The size
//! changes at the start of a phrase, where the song changes, so a chorus
//! comes in big at once. Singing is not scaled: a fish sings out whatever
//! the section.
//!
//! Within the motors' limits, if they are known, the moves are long enough
//! for the motors to make in full, a joint gives way to one it cannot move
//! at the same time as, and a head is not held out longer than its motor
//! may hold it.

use std::collections::HashMap;

use karpaoke_core::{Joint, Limits};

use crate::analysis::{Analysis, Part, level_at};
use crate::cast::{self, Role};
use crate::ensemble::{self, Figure};
use crate::highlights::{pick_highlights, weigh_beats};
use crate::meter::{self, Beat, GRID_SLACK_SECS, Grid};
use crate::rhythm::{Feel, Hit, Rhythm};
use crate::style::Style;

/// When hits come faster than a move can be held, each move is cut to this
/// share of the time to the next hit, so the joint comes back between them
/// and a roll reads as separate hits.
const PULSE_SHARE: f32 = 0.6;
/// A phrase's intensity is its fullness against the phrase this share of the
/// way up the song's phrases from the thinnest, not against the fullest, so
/// one short burst does not make the rest of the song look thin.
const FULLEST_SHARE: f32 = 0.9;
/// Where a head held out as long as its motor may hold it rests, below the
/// half of its travel past which the hold counts.
const HOLD_REST: f32 = 0.4;
/// How long it rests before it turns out again, as a share of the hold.
const HOLD_REST_SHARE: f32 = 0.5;
/// A rest starts at the start of a phrase if one comes after this share of
/// the hold, and before the hold runs out.
const HOLD_EARLIEST_REST: f32 = 0.5;

pub struct Choreographer {
    analysis: Analysis,
    pub style: Style,
    /// What the motors can do, if known.
    pub limits: Option<Limits>,
    /// One role per fish. Change it with [`Choreographer::set_cast`].
    cast: Vec<Role>,
    beats: Vec<Beat>,
    /// How much of the band lands a notable moment on each beat.
    weights: Vec<f32>,
    /// For each beat, how big a highlight of the song it is: 0.0 for most
    /// beats, up to 1.0 for the biggest. Worked out with the standout in
    /// `highlights_standout`.
    highlights: Vec<f32>,
    highlights_standout: f32,
    /// Each voice's loudness, smoothed over `voices_smoothing` seconds.
    voices: HashMap<String, Vec<f32>>,
    voices_smoothing: f32,
    /// The drums read as rhythm, with the settings in `rhythm_for`.
    rhythm: Rhythm,
    rhythm_for: Option<Feel>,
    /// The figure the dancers take through each phrase of `rhythm`.
    figures: Vec<Figure>,
    /// How intense each phrase of `rhythm` is, from 0.0 to 1.0.
    intensities: Vec<f32>,
    /// When each bar starts, in seconds.
    bars: Vec<f32>,
    /// For each fish, the stretches it sings through, head out, as (start,
    /// end) in seconds, in order.
    stretches: Vec<Vec<(f32, f32)>>,
    /// For each fish, the stretches it rests its head in while singing,
    /// having held it out as long as its motor may, in order.
    rests: Vec<Vec<(f32, f32)>>,
    /// Dancers singing for a singer while it rests, in time order.
    stand_ins: Vec<StandIn>,
    /// The head's timing and hold limit that `stretches`, `rests` and
    /// `stand_ins` were worked out for; None after the cast or the phrases
    /// change.
    stretches_for: Option<(f32, f32, Option<f32>)>,
}

/// A dancer singing a singer's part while the singer rests its head.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StandIn {
    start: f32,
    end: f32,
    singer: usize,
    fish: usize,
}

impl Choreographer {
    /// A choreographer for `fish_count` fish, cast automatically from what
    /// is in the song.
    pub fn new(analysis: Analysis, fish_count: usize) -> Self {
        let beats = meter::beats_of(&analysis);
        let cast = cast::auto(&analysis, fish_count);
        let weights = weigh_beats(&analysis, &beats);
        Self {
            weights,
            highlights: Vec::new(),
            highlights_standout: f32::NAN,
            voices: HashMap::new(),
            voices_smoothing: f32::NAN,
            rhythm: Rhythm::default(),
            rhythm_for: None,
            figures: Vec::new(),
            intensities: Vec::new(),
            bars: Grid::new(&beats).bar_starts(),
            analysis,
            style: Style::default(),
            limits: None,
            cast,
            beats,
            stretches: Vec::new(),
            rests: Vec::new(),
            stand_ins: Vec::new(),
            stretches_for: None,
        }
    }

    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    /// The song's beats, in time order.
    pub fn beats(&self) -> &[Beat] {
        &self.beats
    }

    /// The role of each fish.
    pub fn cast(&self) -> &[Role] {
        &self.cast
    }

    pub fn fish_count(&self) -> usize {
        self.cast.len()
    }

    pub fn set_cast(&mut self, cast: Vec<Role>) {
        self.cast = cast;
        self.stretches_for = None;
    }

    /// Cast `fish_count` fish automatically, replacing the current roles.
    pub fn cast_automatically(&mut self, fish_count: usize) {
        self.cast = cast::auto(&self.analysis, fish_count);
        self.stretches_for = None;
    }

    /// Where `joint` of fish number `fish` should be `time` seconds into the
    /// song, from 0.0 (rest) to 1.0 (full travel). Zero for a fish that is
    /// not in the cast.
    pub fn target(&mut self, fish: usize, joint: Joint, time: f32) -> f32 {
        if fish >= self.cast.len() {
            return 0.0;
        }
        self.refresh_highlights();
        self.refresh_voices();
        self.refresh_rhythm();
        self.refresh_stretches();
        // A joint gives way to one before it in [`Joint::ALL`] that its
        // motor cannot move at the same time: singing comes first.
        let gives_way = self.limits.as_ref().is_some_and(|limits| {
            Joint::ALL
                .iter()
                .take_while(|&&other| other != joint)
                .any(|&other| {
                    limits.exclusive(other, joint) && self.wanted(fish, other, time) > 0.0
                })
        });
        if gives_way {
            return 0.0;
        }
        self.wanted(fish, joint, time).clamp(0.0, 1.0)
    }

    /// Where `joint` would go, if nothing else had a say.
    fn wanted(&self, fish: usize, joint: Joint, time: f32) -> f32 {
        match joint {
            Joint::Mouth => self.mouth(fish, time),
            Joint::Head => self.head(fish, time),
            Joint::Tail => self.tail(fish, time),
        }
    }

    /// Seconds for `joint`'s motor to move `size` of its travel, or zero if
    /// its limits are not known.
    fn time_for(&self, joint: Joint, size: f32) -> f32 {
        self.limits
            .as_ref()
            .map_or(0.0, |limits| limits.joint(joint).time_for(size))
    }

    /// How long a nod is held: as the style says, or long enough for the
    /// head to make it, whichever is longer.
    fn nod_length(&self) -> f32 {
        let style = &self.style;
        style
            .head_nod_length
            .max(self.time_for(Joint::Head, style.head_nod))
    }

    /// Snare hits closer than this are too fast for the head: as the style
    /// says, or the time to nod and come back, whichever is longer.
    fn head_fastest(&self) -> f32 {
        let style = &self.style;
        style
            .head_fastest
            .max(2.0 * self.time_for(Joint::Head, style.head_nod))
    }

    /// How long a flap is held: as the style says, or long enough for the
    /// tail to make it, whichever is longer.
    fn flap_length(&self) -> f32 {
        let style = &self.style;
        style
            .tail_flap_length
            .max(self.time_for(Joint::Tail, style.tail_flap))
    }

    /// The part fish number `fish` is singing at `time`, if it is singing:
    /// its own, or the part of a singer it is standing in for.
    pub fn singing(&self, fish: usize, time: f32) -> Option<&str> {
        self.own_part(fish, time).or_else(|| {
            let stand_in = self
                .stand_ins
                .iter()
                .find(|s| s.fish == fish && s.start <= time && time < s.end)?;
            self.own_part(stand_in.singer, time)
        })
    }

    /// The part of its own role fish number `fish` is singing at `time`.
    fn own_part(&self, fish: usize, time: f32) -> Option<&str> {
        self.cast
            .get(fish)?
            .sings
            .iter()
            .map(String::as_str)
            .find(|name| self.part(name).is_some_and(|part| self.playing(part, time)))
    }

    /// Whether fish number `fish` is resting its head at `time`, having held
    /// it out as long as its motor may.
    fn resting(&self, fish: usize, time: f32) -> bool {
        self.rests
            .get(fish)
            .is_some_and(|rests| within(rests, time))
    }

    /// The fish that has the spotlight at `time`: the lead voice if one is
    /// singing, otherwise the singing fish whose part is loudest in the
    /// song. The lower-numbered fish wins a tie. A fish resting its head
    /// gives the spotlight up.
    pub fn spotlight(&self, time: f32) -> Option<usize> {
        let singers = (0..self.cast.len())
            .filter(|&fish| !self.resting(fish, time))
            .filter_map(|fish| Some((fish, self.singing(fish, time)?)));
        let mut best: Option<(usize, (bool, f32))> = None;
        for (fish, name) in singers {
            let rank = (
                cast::is_lead_voice(name),
                self.part(name).map_or(0.0, |part| part.presence),
            );
            if best.is_none_or(|(_, held)| rank > held) {
                best = Some((fish, rank));
            }
        }
        best.map(|(fish, _)| fish)
    }

    fn part(&self, name: &str) -> Option<&Part> {
        self.analysis.part(name)
    }

    fn playing(&self, part: &Part, time: f32) -> bool {
        part.is_playing(time, self.style.head_turn_early, self.style.head_linger)
    }

    fn mouth(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        let Some(name) = self.singing(fish, time) else {
            return 0.0;
        };
        let rate = self.analysis.envelope_rate;
        let level = self
            .voices
            .get(name)
            .map_or(0.0, |level| level_at(level, rate, time));
        let range = (style.mouth_open_level - style.mouth_closed_level).max(f32::EPSILON);
        let open = ((level - style.mouth_closed_level) / range).clamp(0.0, 1.0);
        open.powf(style.mouth_curve)
    }

    fn head(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        let nod_length = self.nod_length();
        let beat = self
            .beat_before(time)
            .filter(|(_, beat)| time - beat.time < nod_length);
        let highlight = beat.map_or(0.0, |(index, _)| self.highlights[index]);

        if self.singing(fish, time).is_some() {
            let mut out = if self.spotlight(time) == Some(fish) {
                1.0
            } else {
                style.head_support
            };
            if self.resting(fish, time) {
                out = out.min(HOLD_REST);
            }
            // Turned out to sing, it still marks the song's highlights: a
            // dip back towards the plaque, as deep as the highlight is big.
            return out * (1.0 - style.head_bump * highlight);
        }

        let size = self.size_at(time);
        let Some(snare) = self.rhythm.head() else {
            // No snare to follow: mark the bars instead.
            return size
                * beat
                    .filter(|(_, beat)| beat.downbeat)
                    .map_or(0.0, |(_, beat)| {
                        style.head_nod * self.keeping_time(beat.time)
                    });
        };
        // A run of fast hits is shared with the tail: the head takes the
        // first, the third and so on.
        let hit = pulse(snare, time, nod_length, |index| {
            self.place_in_run(snare, index).is_multiple_of(2)
                && self.joins(fish, Joint::Head, &snare[index])
        });
        size * match hit {
            // A fill or an entry is played as big as the head goes.
            Some(hit) if hit.accent => 1.0,
            // A highlight makes the nod for its hit bigger. It does not
            // start a nod where there is no hit.
            Some(hit) => (style.head_nod * hit.size).max(highlight),
            None => 0.0,
        }
    }

    /// Where the played hit numbered `index` comes in its run of played
    /// hits that follow each other too fast for the head: 0 for the first,
    /// or for a hit on its own.
    fn place_in_run(&self, hits: &[Hit], index: usize) -> usize {
        let mut place = 0;
        let mut later = hits[index].time;
        for earlier in hits[..index].iter().rev().filter(|hit| hit.is_played()) {
            if later - earlier.time >= self.head_fastest() {
                break;
            }
            place += 1;
            later = earlier.time;
        }
        place
    }

    fn tail(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        let length = self.flap_length();
        // A singing fish keeps its tail quiet.
        let reach = if self.singing(fish, time).is_some() {
            style.tail_flap_singing
        } else {
            style.tail_flap
        };
        let beat = self
            .beat_before(time)
            .filter(|(_, beat)| time - beat.time < length);

        let reach = reach * self.size_at(time);
        let (kick, snare) = (self.rhythm.tail(), self.rhythm.head());
        if kick.is_none() && snare.is_none() {
            // No drums to follow: mark the beats instead.
            return reach * beat.map_or(0.0, |(_, beat)| self.keeping_time(beat.time));
        }
        let joins = |hit: &Hit| self.joins(fish, Joint::Tail, hit);
        let own = kick
            .and_then(|kick| pulse(kick, time, length, |index| joins(&kick[index])))
            .map(|hit| hit.reach());
        // The snare hits the head is too slow for.
        let for_head = snare.and_then(|snare| {
            pulse(snare, time, length, |index| {
                !self.place_in_run(snare, index).is_multiple_of(2) && joins(&snare[index])
            })
            .map(|hit| hit.reach())
        });
        let Some(flap) = own.into_iter().chain(for_head).reduce(f32::max) else {
            return 0.0;
        };
        // A highlight makes the flap for its hit a full one. It does not
        // start a flap where there is no hit.
        let highlight = beat.is_some_and(|(index, _)| self.highlights[index] > 0.0);
        reach * if highlight { 1.0 } else { flap }
    }

    /// Whether fish number `fish` makes the move of `joint` for `hit`, or
    /// leaves it to the other dancers.
    fn joins(&self, fish: usize, joint: Joint, hit: &Hit) -> bool {
        let dancing = |fish: usize| self.singing(fish, hit.time).is_none();
        if !self.style.figures || !dancing(fish) {
            return true;
        }
        let dancers = (0..self.cast.len()).filter(|&other| dancing(other)).count();
        if dancers < 2 {
            return true;
        }
        let rank = (0..fish).filter(|&other| dancing(other)).count();
        if let Some(number) = hit.fill {
            // A fill goes around the dancers, one hit each.
            return number % dancers == rank;
        }
        if hit.accent {
            // The hits that bring the drums in are everybody's.
            return true;
        }
        let (figure, bar) = self.figure_at(hit.time + GRID_SLACK_SECS);
        figure.includes(rank, joint == Joint::Tail, bar)
    }

    /// The figure the dancers are in at `time`, as of the last call to
    /// [`Choreographer::target`], and the number of the bar within its
    /// phrase, from 0.
    pub fn figure_at(&self, time: f32) -> (Figure, usize) {
        let phrases = self.rhythm.phrases();
        let Some(phrase) = phrases
            .partition_point(|&start| start <= time)
            .checked_sub(1)
        else {
            return (Figure::Together, 0);
        };
        let bar_of = |time: f32| self.bars.partition_point(|&start| start <= time);
        let figure = self
            .figures
            .get(phrase)
            .copied()
            .unwrap_or(Figure::Together);
        (figure, bar_of(time).saturating_sub(bar_of(phrases[phrase])))
    }

    /// How intense the section of the song is at `time`, from 0.0 to 1.0,
    /// as of the last call to [`Choreographer::target`]: how full the band
    /// is in its phrase, against the song's fullest phrases.
    pub fn intensity_at(&self, time: f32) -> f32 {
        let phrase = self
            .rhythm
            .phrases()
            .partition_point(|&start| start <= time)
            .checked_sub(1);
        phrase
            .and_then(|phrase| self.intensities.get(phrase))
            .copied()
            .unwrap_or(1.0)
    }

    /// How big the dancing is at `time`, as a share of full size. A move
    /// on a hit a little ahead of the beat that starts a phrase belongs to
    /// that phrase, as in [`Choreographer::figure_at`].
    fn size_at(&self, time: f32) -> f32 {
        let dynamics = self.style.section_dynamics.clamp(0.0, 1.0);
        1.0 - dynamics * (1.0 - self.intensity_at(time + GRID_SLACK_SECS))
    }

    /// How big a move that only marks the beat at `time` is. The fish keep
    /// time like this in a song with no drums, and not at all while the
    /// drums of a song that has them are resting.
    fn keeping_time(&self, time: f32) -> f32 {
        match self.part("drums") {
            Some(drums) if drums.is_playing(time, 0.0, 0.0) => 1.0,
            Some(_) => 0.0,
            None => self.style.quiet_beat,
        }
    }

    /// The most recent beat at or before `time`, with its number.
    fn beat_before(&self, time: f32) -> Option<(usize, Beat)> {
        let after = self.beats.partition_point(|beat| beat.time <= time);
        let index = after.checked_sub(1)?;
        Some((index, self.beats[index]))
    }

    /// Read the drums again if the style has changed.
    fn refresh_rhythm(&mut self) {
        let feel = Feel {
            hit_salience: self.style.hit_salience,
            soft_hit: self.style.soft_hit,
            entry_breath: self.style.entry_breath,
            half_time_above: self.style.half_time_above,
        };
        if self.rhythm_for != Some(feel) {
            self.rhythm = Rhythm::read(&self.analysis, &self.beats, feel);
            self.rhythm_for = Some(feel);
            // The rests start and end with the phrases.
            self.stretches_for = None;
            self.figures = ensemble::figures(&self.analysis, &self.rhythm);
            self.intensities = intensities(&ensemble::phrase_fullness(
                &self.analysis,
                self.rhythm.phrases(),
            ));
        }
    }

    /// The drums of the song read as rhythm, as of the last call to
    /// [`Choreographer::target`].
    pub fn rhythm(&self) -> &Rhythm {
        &self.rhythm
    }

    /// Smooth the voices again if the style has changed.
    /// Work out again the stretches each fish sings through, where it rests
    /// its head, and who stands in for it, if the cast, the head's timing,
    /// its hold limit or the phrases have changed.
    fn refresh_stretches(&mut self) {
        let hold = self
            .limits
            .as_ref()
            .and_then(|limits| limits.joint(Joint::Head).max_hold)
            .filter(|&hold| hold > 0.0);
        let key = (self.style.head_turn_early, self.style.head_linger, hold);
        if self.stretches_for == Some(key) {
            return;
        }
        let (early, linger, _) = key;
        self.stretches = self
            .cast
            .iter()
            .map(|role| {
                let mut spans: Vec<(f32, f32)> = role
                    .sings
                    .iter()
                    .filter_map(|name| self.part(name))
                    .flat_map(|part| part.spans.iter())
                    .map(|&(start, end)| (start - early, end + linger))
                    .collect();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut merged: Vec<(f32, f32)> = Vec::new();
                for (start, end) in spans {
                    match merged.last_mut() {
                        Some(last) if start <= last.1 => last.1 = last.1.max(end),
                        _ => merged.push((start, end)),
                    }
                }
                merged
            })
            .collect();
        let phrases = self.rhythm.phrases();
        self.rests = self
            .stretches
            .iter()
            .map(|stretches| match hold {
                Some(hold) => stretches
                    .iter()
                    .flat_map(|&stretch| rests_within(stretch, hold, phrases))
                    .collect(),
                None => Vec::new(),
            })
            .collect();
        self.stand_ins = stand_ins(&self.stretches, &self.rests);
        self.stretches_for = Some(key);
    }

    fn refresh_voices(&mut self) {
        let smoothing = self.style.mouth_smoothing;
        if self.voices_smoothing == smoothing {
            return;
        }
        let frames = (smoothing * self.analysis.envelope_rate / 2.0) as usize;
        self.voices = self
            .analysis
            .present_parts()
            .filter(|(name, _)| cast::CASTABLE.contains(name))
            .map(|(name, part)| (name.to_owned(), smooth(&part.level, frames)))
            .collect();
        self.voices_smoothing = smoothing;
    }

    /// Pick the song's highlights again if the style has changed.
    fn refresh_highlights(&mut self) {
        let standout = self.style.head_bump_standout;
        if self.highlights_standout != standout {
            self.highlights = pick_highlights(&self.weights, standout);
            self.highlights_standout = standout;
        }
    }
}

/// Each phrase's intensity, given how full each is: its fullness against
/// the phrase [`FULLEST_SHARE`] of the way up, at most 1.0.
fn intensities(fullness: &[f32]) -> Vec<f32> {
    let mut sorted = fullness.to_vec();
    sorted.sort_by(f32::total_cmp);
    let index = ((sorted.len().saturating_sub(1)) as f32 * FULLEST_SHARE).round() as usize;
    let fullest = sorted.get(index).copied().unwrap_or(0.0);
    fullness
        .iter()
        .map(|&full| {
            if fullest > 0.0 {
                (full / fullest).min(1.0)
            } else {
                1.0
            }
        })
        .collect()
}

/// Whether `time` falls in one of `stretches`, which are in order.
fn within(stretches: &[(f32, f32)], time: f32) -> bool {
    let next = stretches.partition_point(|&(_, end)| end <= time);
    stretches.get(next).is_some_and(|&(start, _)| start <= time)
}

/// Where a head singing through `stretch` rests, if it may be held out for
/// at most `hold` seconds: a rest of [`HOLD_REST_SHARE`] of the hold before
/// it turns out again. A rest starts at the start of a phrase if one comes
/// late enough in the hold, and ends at one if one comes soon enough after
/// the rest is long enough, so the head turns with the song.
fn rests_within((start, end): (f32, f32), hold: f32, phrases: &[f32]) -> Vec<(f32, f32)> {
    let rest = hold * HOLD_REST_SHARE;
    let mut rests = Vec::new();
    let mut out_since = start;
    while out_since + hold < end {
        let deadline = out_since + hold;
        let from = phrases
            .iter()
            .rev()
            .find(|&&p| p <= deadline && p >= out_since + hold * HOLD_EARLIEST_REST)
            .copied()
            .unwrap_or(deadline);
        let rested = from + rest;
        let until = phrases
            .iter()
            .find(|&&p| p >= rested && p <= rested + rest)
            .copied()
            .unwrap_or(rested)
            .min(end);
        rests.push((from, until));
        out_since = until;
    }
    rests
}

/// For each singer's rest, the lowest-numbered fish free to sing for it:
/// one not singing itself, nor standing in for another, at any time in the
/// rest.
fn stand_ins(stretches: &[Vec<(f32, f32)>], rests: &[Vec<(f32, f32)>]) -> Vec<StandIn> {
    let overlaps = |a: (f32, f32), b: (f32, f32)| a.0 < b.1 && b.0 < a.1;
    let mut stand_ins: Vec<StandIn> = Vec::new();
    let mut all: Vec<(usize, (f32, f32))> = rests
        .iter()
        .enumerate()
        .flat_map(|(singer, rests)| rests.iter().map(move |&rest| (singer, rest)))
        .collect();
    all.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
    for (singer, rest) in all {
        let free = (0..stretches.len()).find(|&fish| {
            fish != singer
                && !stretches[fish].iter().any(|&s| overlaps(s, rest))
                && !stand_ins
                    .iter()
                    .any(|s| s.fish == fish && overlaps((s.start, s.end), rest))
        });
        if let Some(fish) = free {
            stand_ins.push(StandIn {
                start: rest.0,
                end: rest.1,
                singer,
                fish,
            });
        }
    }
    stand_ins
}

/// The hit among `hits` whose move is being held at `time`, going by
/// the played hits that `counts` accepts by their number: the latest
/// one, for `length` seconds or until the next is on its way.
fn pulse(hits: &[Hit], time: f32, length: f32, counts: impl Fn(usize) -> bool) -> Option<Hit> {
    let counts = |index: usize| hits[index].is_played() && counts(index);
    let after = hits.partition_point(|hit| hit.time <= time);
    let index = (0..after)
        .rev()
        .take_while(|&index| time - hits[index].time < length)
        .find(|&index| counts(index))?;
    let hit = hits[index];
    // Let go early if another hit is on its way.
    let held = (after..hits.len())
        .take_while(|&next| hits[next].time < hit.time + length / PULSE_SHARE)
        .find(|&next| counts(next))
        .map_or(length, |next| (hits[next].time - hit.time) * PULSE_SHARE);
    (time - hit.time < held).then_some(hit)
}

/// Average each value with the `reach` values either side of it. The
/// average is centred, so the result does not lag behind the original.
fn smooth(level: &[f32], reach: usize) -> Vec<f32> {
    if reach == 0 {
        return level.to_vec();
    }
    // Running totals, so each average is one subtraction.
    let mut total = 0.0_f64;
    let totals: Vec<f64> = std::iter::once(0.0)
        .chain(level.iter().map(|&value| {
            total += f64::from(value);
            total
        }))
        .collect();
    (0..level.len())
        .map(|i| {
            let from = i.saturating_sub(reach);
            let to = (i + reach + 1).min(level.len());
            ((totals[to] - totals[from]) / (to - from) as f64) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::testing::Song;

    /// Ten seconds at two beats a second, four beats to the bar.
    ///
    /// A voice sings from 2 s to 4 s. A guitar plays throughout, with a note
    /// at 6.1 s. The drums hit at full strength on every beat up to 7 s and
    /// are silent after that, apart from one off-beat hit at 6.25 s.
    fn song() -> Analysis {
        let on_beats: Vec<f32> = (0..=14).map(|i| i as f32 * 0.5).collect();
        let mut drums = on_beats.clone();
        drums.push(6.25);
        drums.sort_by(f32::total_cmp);
        Song::new(10)
            .part("vocals", 0.4, &[(2.0, 4.0)], &[])
            .part("guitar", 0.3, &[(0.0, 10.0)], &[6.1])
            .part("drums", 0.4, &[(0.0, 7.0)], &drums)
            .part("kick", 0.4, &[(0.0, 7.0)], &on_beats)
            .part("snare", 0.4, &[(0.0, 7.0)], &[6.25])
            .build()
    }

    fn solo() -> Choreographer {
        even(Choreographer::new(song(), 1))
    }

    /// Make every move the same size wherever its hit falls in the bar, for
    /// tests that are about which joint moves and when.
    /// The sections are danced the same, too.
    fn even(mut fish: Choreographer) -> Choreographer {
        fish.style.soft_hit = 1.0;
        fish.style.section_dynamics = 0.0;
        fish
    }

    /// Every joint as fast as `max_speed`, and quick to get there.
    fn limits(max_speed: f32) -> Limits {
        Limits {
            joints: [karpaoke_core::JointLimits {
                max_speed,
                max_accel: 1000.0,
                max_hold: None,
            }; 3],
            exclusive: Vec::new(),
        }
    }

    #[test]
    fn a_slow_tail_holds_its_flaps_long_enough_to_make_them() {
        // Kicks every half second; a flap is held for 0.18 s.
        let mut fish = solo();
        assert!(fish.target(0, Joint::Tail, 0.5) > 0.5);
        assert_eq!(fish.target(0, Joint::Tail, 0.75), 0.0);
        // At two travels a second a flap takes half a second, so it is held
        // until the next kick is on its way.
        fish.limits = Some(limits(2.0));
        assert!(fish.target(0, Joint::Tail, 0.75) > 0.5);
        assert_eq!(fish.target(0, Joint::Tail, 0.95), 0.0);
        // A fast one changes nothing.
        fish.limits = Some(limits(20.0));
        assert_eq!(fish.target(0, Joint::Tail, 0.75), 0.0);
    }

    #[test]
    fn a_tail_on_the_heads_motor_keeps_still_while_the_head_is_out() {
        let mut fish = solo();
        // Singing, it still flaps a little on the kick.
        assert!(fish.target(0, Joint::Head, 3.0) > 0.5);
        assert!(fish.target(0, Joint::Tail, 3.0) > 0.0);
        let mut shared = limits(20.0);
        shared.exclusive.push([Joint::Tail, Joint::Head]);
        fish.limits = Some(shared);
        assert!(fish.target(0, Joint::Head, 3.0) > 0.5);
        assert_eq!(fish.target(0, Joint::Tail, 3.0), 0.0);
        // Dancing, with the head at rest between nods, it flaps.
        assert!(fish.target(0, Joint::Tail, 6.0) > 0.0);
    }

    #[test]
    fn a_head_held_out_as_long_as_it_may_rests_and_turns_out_again() {
        let mut fish = solo();
        let mut held = limits(20.0);
        held.joints[Joint::Head.index()].max_hold = Some(0.5);
        fish.limits = Some(held);
        // The voice sings from 2 s to 4 s; the head turns out at 1.75 s.
        let start = 2.0 - fish.style.head_turn_early;
        assert!(fish.target(0, Joint::Head, start + 0.1) > 0.5);
        let (from, until) = fish.rests[0][0];
        assert!(from > start && from <= start + 0.5, "{from}");
        let resting = fish.target(0, Joint::Head, f32::midpoint(from, until));
        assert!(resting > 0.0 && resting <= HOLD_REST, "got {resting}");
        assert!(fish.target(0, Joint::Head, until + 0.05) > 0.5);
        // Its mouth sings on.
        assert!(fish.target(0, Joint::Mouth, f32::midpoint(from, until)) > 0.0);
    }

    #[test]
    fn a_dancer_sings_for_a_singer_resting_its_head() {
        let mut fish = even(Choreographer::new(song(), 2));
        fish.set_cast(vec![Role::of("vocals"), Role::dancer()]);
        let mut held = limits(20.0);
        held.joints[Joint::Head.index()].max_hold = Some(0.5);
        fish.limits = Some(held);
        fish.target(0, Joint::Head, 0.0);
        let (from, until) = fish.rests[0][0];
        let middle = f32::midpoint(from, until);
        assert_eq!(fish.singing(1, middle), Some("vocals"));
        assert!(
            fish.target(1, Joint::Head, middle) > 0.9,
            "out, in the spotlight"
        );
        assert!(fish.target(0, Joint::Head, middle) <= HOLD_REST);
        assert_eq!(fish.singing(1, until + 0.05), None, "and dances again");
    }

    #[test]
    fn rests_turn_with_the_phrases_where_they_can() {
        // Out from 0 s to 30 s, held at most 10 s, resting 5 s at a time.
        let none = rests_within((0.0, 30.0), 10.0, &[]);
        assert_eq!(none, vec![(10.0, 15.0), (25.0, 30.0)]);
        // A phrase at 8 s starts the rest early, and one at 14 s ends it
        // late enough for a full rest.
        let phrased = rests_within((0.0, 30.0), 10.0, &[8.0, 14.0, 22.0]);
        assert_eq!(phrased[0], (8.0, 14.0));
        // A phrase too early in the hold, or too late after the rest, is
        // not waited for.
        let early = rests_within((0.0, 12.0), 10.0, &[3.0, 30.0]);
        assert_eq!(early, vec![(10.0, 12.0)]);
    }

    #[test]
    fn mouth_opens_only_when_there_is_voice() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Mouth, 1.0), 0.0);
        assert_eq!(fish.target(0, Joint::Mouth, 3.0), 1.0);
        assert_eq!(fish.target(0, Joint::Mouth, 6.0), 0.0);
    }

    #[test]
    fn head_turns_out_before_a_phrase_and_lingers_after() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Head, 1.9), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 3.3), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 4.3), 1.0);
        // Well clear of the phrase and of any nod.
        assert_eq!(fish.target(0, Joint::Head, 5.3), 0.0);
    }

    #[test]
    fn nothing_moves_just_to_keep_time() {
        // The kick hits on the odd seconds and the snare on the even ones,
        // which leaves every other beat with no hit.
        let song = Song::new(10)
            .part(
                "drums",
                0.4,
                &[(0.0, 10.0)],
                &[1., 2., 3., 4., 5., 6., 7., 8.],
            )
            .part("kick", 0.4, &[(0.0, 10.0)], &[1.0, 3.0, 5.0, 7.0])
            .part("snare", 0.4, &[(0.0, 10.0)], &[2.0, 4.0, 6.0, 8.0])
            .build();
        let mut fish = even(Choreographer::new(song, 1));
        // The kick is the tail's alone, the snare the head's alone.
        assert_eq!(fish.target(0, Joint::Tail, 3.05), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 3.05), 0.0);
        assert_eq!(fish.target(0, Joint::Head, 4.05), 0.5);
        assert_eq!(fish.target(0, Joint::Tail, 4.05), 0.0);
        for beat in [3.5, 4.5, 5.5] {
            assert_eq!(fish.target(0, Joint::Tail, beat + 0.05), 0.0);
            assert_eq!(fish.target(0, Joint::Head, beat + 0.05), 0.0);
        }
    }

    #[test]
    fn tail_flaps_on_each_kick_and_rests_between() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Tail, 5.05), 1.0);
        assert_eq!(fish.target(0, Joint::Tail, 5.3), 0.0);
        assert_eq!(fish.target(0, Joint::Tail, 5.55), 1.0);
    }

    #[test]
    fn a_hard_kick_between_beats_flaps_the_tail() {
        // A kick at 6.25 s, between the beats at 6.0 s and 6.5 s.
        let song = Song::new(10)
            .part("drums", 0.4, &[(0.0, 10.0)], &[6.25])
            .part("kick", 0.4, &[(0.0, 10.0)], &[6.25])
            .build();
        let mut fish = Choreographer::new(song, 1);
        assert_eq!(fish.target(0, Joint::Tail, 6.3), 1.0);
        assert_eq!(fish.target(0, Joint::Tail, 6.2), 0.0);
        // A hit that does not stand out is left alone, even in the last bar
        // of a phrase, where less is asked of it.
        fish.style.hit_salience = 1.5;
        assert_eq!(fish.target(0, Joint::Tail, 6.3), 0.0);
    }

    #[test]
    fn the_hits_that_bring_the_drums_in_are_not_lost() {
        // Two hits a quarter of a second apart; the analysis has the drums
        // starting just after the first, which is on a beat.
        let song = Song::new(10)
            .part("drums", 0.4, &[(4.02, 10.0)], &[4.0, 4.25])
            .build();
        let mut fish = Choreographer::new(song, 1);
        assert_eq!(fish.target(0, Joint::Tail, 3.55), 0.0);
        assert_eq!(fish.target(0, Joint::Tail, 4.05), 1.0);
        assert_eq!(fish.target(0, Joint::Tail, 4.21), 0.0);
        assert_eq!(fish.target(0, Joint::Tail, 4.3), 1.0);
    }

    #[test]
    fn tail_is_still_while_the_drums_rest() {
        let mut fish = solo();
        // Beat at 8.5 s, after the drums stop.
        assert_eq!(fish.target(0, Joint::Tail, 8.55), 0.0);
    }

    #[test]
    fn tail_keeps_time_quietly_in_a_song_with_no_drums() {
        let song = Song::new(10)
            .part("vocals", 0.4, &[(2.0, 4.0)], &[])
            .build();
        let mut fish = even(Choreographer::new(song, 1));
        assert_eq!(fish.target(0, Joint::Tail, 8.55), 0.4);
    }

    #[test]
    fn tail_flaps_less_while_singing() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Tail, 3.05), 0.3);
    }

    #[test]
    fn head_bumps_only_where_the_band_hits_together() {
        // The drums hit every beat; the guitar joins them on one, at 4 s.
        let on_beats: Vec<f32> = (0..=14).map(|i| i as f32 * 0.5).collect();
        let song = Song::new(10)
            .part("vocals", 0.4, &[(2.0, 6.0)], &[])
            .part("drums", 0.4, &[(0.0, 7.0)], &on_beats)
            .part("guitar", 0.3, &[(0.0, 10.0)], &[4.0])
            .build();
        let mut fish = Choreographer::new(song, 1);
        assert_eq!(fish.target(0, Joint::Head, 4.05), 0.5);
        // An ordinary beat of the groove, the start of an ordinary bar, and
        // the time between beats.
        assert_eq!(fish.target(0, Joint::Head, 3.05), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 2.05), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 4.3), 1.0);
    }

    #[test]
    fn a_steady_groove_has_no_highlights_however_hard_it_hits() {
        // Four beats to the bar, the first of each much the heaviest.
        let weights: Vec<f32> = (0..32)
            .map(|i| if i % 4 == 0 { 1.0 } else { 0.3 })
            .collect();
        assert!(pick_highlights(&weights, 0.1).iter().all(|&h| h == 0.0));
    }

    #[test]
    fn a_hit_after_a_stop_is_a_highlight() {
        let mut weights = vec![0.0; 24];
        weights[12] = 0.2;
        let highlights = pick_highlights(&weights, 0.1);
        assert_eq!(highlights[12], 1.0);
        assert_eq!(highlights.iter().filter(|&&h| h > 0.0).count(), 1);
    }

    #[test]
    fn head_nods_on_the_snare_while_dancing() {
        let mut fish = solo();
        // The snare hits at 6.25 s. The bar starts at 6.0 s, on the kick.
        assert_eq!(fish.target(0, Joint::Head, 6.3), 0.5);
        assert_eq!(fish.target(0, Joint::Head, 6.05), 0.0);
        assert_eq!(fish.target(0, Joint::Tail, 6.05), 1.0);
    }

    #[test]
    fn head_nods_on_each_bar_in_a_song_with_no_snare() {
        let on_beats: Vec<f32> = (0..20).map(|i| i as f32 * 0.5).collect();
        let song = Song::new(10)
            .part("drums", 0.4, &[(0.0, 10.0)], &on_beats)
            .build();
        let mut fish = Choreographer::new(song, 1);
        // Bar starts at 6.0 s; 6.5 s is an ordinary beat.
        assert_eq!(fish.target(0, Joint::Head, 6.05), 0.5);
        assert_eq!(fish.target(0, Joint::Head, 6.55), 0.0);
    }

    #[test]
    fn a_fast_snare_pattern_goes_head_then_tail() {
        // Snare hits a fifth of a second apart, faster than the head can
        // follow, then one on its own. All fall between beats. The three
        // bring the drums in, so they are played big.
        let song = Song::new(10)
            .part("snare", 0.4, &[(0.0, 10.0)], &[5.2, 5.4, 5.6, 7.3])
            .build();
        let mut fish = even(Choreographer::new(song, 1));
        let head = |fish: &mut Choreographer, time| fish.target(0, Joint::Head, time);
        let tail = |fish: &mut Choreographer, time| fish.target(0, Joint::Tail, time);
        // First hit: head.
        assert_eq!(head(&mut fish, 5.25), 1.0);
        assert_eq!(tail(&mut fish, 5.25), 0.0);
        // Second: tail, while the head comes back.
        assert_eq!(head(&mut fish, 5.45), 0.0);
        assert_eq!(tail(&mut fish, 5.45), 1.0);
        // Third: head again.
        assert_eq!(head(&mut fish, 5.65), 1.0);
        // An ordinary hit on its own is the head's, at the size of a nod.
        assert_eq!(head(&mut fish, 7.35), 0.5);
        assert_eq!(tail(&mut fish, 7.35), 0.0);
    }

    #[test]
    fn a_roll_reads_as_separate_hits() {
        // Drum hits a tenth of a second apart, between beats and faster
        // than a flap is held.
        let song = Song::new(10)
            .part("drums", 0.4, &[(0.0, 10.0)], &[5.2, 5.3, 5.4])
            .build();
        let mut fish = Choreographer::new(song, 1);
        assert_eq!(fish.target(0, Joint::Tail, 5.22), 1.0);
        // Let go before the next hit.
        assert_eq!(fish.target(0, Joint::Tail, 5.28), 0.0);
        assert_eq!(fish.target(0, Joint::Tail, 5.32), 1.0);
        // The last one is held for the whole flap.
        assert_eq!(fish.target(0, Joint::Tail, 5.45), 1.0);
    }

    #[test]
    fn a_highlight_makes_its_hit_bigger_without_adding_a_move() {
        // The kick hits on the odd seconds and the snare on the even ones.
        // The guitar joins the snare at 4 s and the kick at 5 s.
        let song = Song::new(10)
            .part(
                "drums",
                0.4,
                &[(0.0, 10.0)],
                &[1., 2., 3., 4., 5., 6., 7., 8.],
            )
            .part("kick", 0.4, &[(0.0, 10.0)], &[1.0, 3.0, 5.0, 7.0])
            .part("snare", 0.4, &[(0.0, 10.0)], &[2.0, 4.0, 6.0, 8.0])
            .part("guitar", 0.5, &[(0.0, 10.0)], &[4.0, 5.0])
            .build();
        let mut fish = Choreographer::new(song, 1);
        // On the snare: a full nod, and the tail stays where it is.
        assert_eq!(fish.target(0, Joint::Head, 4.05), 1.0);
        assert_eq!(fish.target(0, Joint::Tail, 4.05), 0.0);
        // On the kick: the tail's, and the head stays where it is.
        assert_eq!(fish.target(0, Joint::Tail, 5.05), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 5.05), 0.0);
        // An ordinary snare hit.
        assert_eq!(fish.target(0, Joint::Head, 6.05), 0.5);
    }

    #[test]
    fn two_hits_that_bring_the_drums_in_stand_on_their_own() {
        // Silence, then two snare hits a quarter of a second apart, the
        // first on a beat. The kick starts the groove half a second later
        // and hits on every beat.
        let groove: Vec<f32> = (10..20).map(|i| i as f32 * 0.5).collect();
        let mut all = vec![4.0, 4.25];
        all.extend(&groove);
        let song = Song::new(10)
            .part("drums", 0.4, &[(4.0, 10.0)], &all)
            .part("snare", 0.4, &[(4.0, 10.0)], &[4.0, 4.25])
            .part("kick", 0.4, &[(4.0, 10.0)], &groove)
            .build();
        let mut fish = Choreographer::new(song, 1);
        let moving = |fish: &mut Choreographer, time: f32| {
            [Joint::Head, Joint::Tail].map(|joint| fish.target(0, joint, time) > 0.0)
        };
        // Nothing before.
        assert_eq!(moving(&mut fish, 3.55), [false, false]);
        assert_eq!(moving(&mut fish, 3.95), [false, false]);
        // First hit: the head, alone. Second: the tail, alone.
        assert_eq!(moving(&mut fish, 4.05), [true, false]);
        assert_eq!(moving(&mut fish, 4.3), [false, true]);
        // Then a breath: the kicks at 5.0 s are let go by.
        assert_eq!(moving(&mut fish, 4.55), [false, false]);
        assert_eq!(moving(&mut fish, 5.03), [false, false]);
        // The groove is picked up from 5.5 s.
        assert_eq!(moving(&mut fish, 5.53), [false, true]);
        // With no breath asked for, the kick at 5.0 s moves the tail.
        fish.style.entry_breath = 0.0;
        assert_eq!(moving(&mut fish, 5.03), [false, true]);
    }

    #[test]
    fn a_highlight_with_no_drum_on_it_moves_no_dancer() {
        // No drums yet; the guitar and bass land together at 4 s.
        let song = Song::new(10)
            .part("guitar", 0.5, &[(0.0, 10.0)], &[4.0])
            .part("bass", 0.4, &[(0.0, 10.0)], &[4.0])
            .part("drums", 0.4, &[(8.0, 10.0)], &[8.0])
            .build();
        let mut fish = Choreographer::new(song, 2);
        for who in 0..2 {
            assert_eq!(fish.target(who, Joint::Head, 4.05), 0.0);
            assert_eq!(fish.target(who, Joint::Tail, 4.05), 0.0);
        }
    }

    #[test]
    fn mouth_does_not_chatter_on_a_fluttering_voice() {
        // A voice whose level flips between 0.2 and 0.8 every hundredth of
        // a second.
        let mut song = Song::new(10)
            .part("vocals", 0.4, &[(2.0, 4.0)], &[])
            .build();
        let level = &mut song.parts.get_mut("vocals").unwrap().level;
        for (i, value) in level.iter_mut().enumerate().take(400).skip(200) {
            *value = if i % 2 == 0 { 0.2 } else { 0.8 };
        }
        let mut fish = Choreographer::new(song, 1);
        let a = fish.target(0, Joint::Mouth, 3.0);
        let b = fish.target(0, Joint::Mouth, 3.01);
        assert!((a - b).abs() < 0.06, "{a} and {b}");
        fish.style.mouth_smoothing = 0.0;
        let a = fish.target(0, Joint::Mouth, 3.0);
        let b = fish.target(0, Joint::Mouth, 3.01);
        assert!((a - b).abs() > 0.5, "{a} and {b}");
    }

    #[test]
    fn a_fish_with_nothing_to_sing_only_dances() {
        let mut fish = even(Choreographer::new(song(), 2));
        assert_eq!(fish.cast()[1], Role::dancer());
        // While the other fish sings, this one keeps its head back and its
        // mouth shut, and flaps its tail on the kick at full size.
        assert_eq!(fish.singing(1, 3.0), None);
        assert_eq!(fish.target(1, Joint::Mouth, 3.0), 0.0);
        assert_eq!(fish.target(1, Joint::Head, 3.3), 0.0);
        assert_eq!(fish.target(1, Joint::Tail, 3.05), 1.0);
    }

    #[test]
    fn a_fish_falls_back_to_the_next_voice_it_can_sing() {
        let song = Song::new(10)
            .part("lead", 0.3, &[(2.0, 4.0)], &[])
            .part("backing", 0.5, &[(2.0, 6.0)], &[])
            .build();
        let mut fish = Choreographer::new(song, 1);
        fish.set_cast(vec![Role {
            sings: vec!["lead".into(), "backing".into()],
        }]);
        assert_eq!(fish.singing(0, 3.0), Some("lead"));
        assert_eq!(fish.singing(0, 5.0), Some("backing"));
    }

    #[test]
    fn the_lead_voice_has_the_spotlight_and_other_singers_turn_part_way() {
        let song = Song::new(10)
            .part("lead", 0.3, &[(2.0, 4.0)], &[])
            .part("backing", 0.5, &[(2.0, 6.0)], &[])
            .build();
        let mut fish = Choreographer::new(song, 2);
        assert_eq!(fish.spotlight(3.0), Some(0));
        // Between beats, so no bump is due.
        assert_eq!(fish.target(0, Joint::Head, 3.3), 1.0);
        assert_eq!(fish.target(1, Joint::Head, 3.3), 0.6);
        // Once the lead rests, the backing fish has it.
        assert_eq!(fish.spotlight(5.0), Some(1));
        assert_eq!(fish.target(1, Joint::Head, 5.3), 1.0);
    }

    #[test]
    fn a_fish_outside_the_cast_stays_at_rest() {
        let mut fish = solo();
        assert_eq!(fish.target(3, Joint::Tail, 5.05), 0.0);
    }

    /// Sixteen bars of kick on one and three and snare on two and four, in
    /// four phrases, with a guitar in the second and the fourth. Nobody
    /// sings, so every fish dances.
    fn band() -> Song {
        let on = |places: [f32; 2]| -> Vec<f32> {
            (0..16)
                .flat_map(|bar| places.map(|beat| bar as f32 * 2.0 + beat * 0.5))
                .collect()
        };
        let mut snare = on([1.0, 3.0]);
        // A fill at the end of the second phrase.
        snare.extend([15.125, 15.25, 15.375]);
        snare.sort_by(f32::total_cmp);
        Song::new(32)
            .part("drums", 0.4, &[(0.0, 32.0)], &[])
            .part("guitar", 0.4, &[(8.0, 16.0), (24.0, 32.0)], &[])
            .part("kick", 0.4, &[(0.0, 32.0)], &on([0.0, 2.0]))
            .part("snare", 0.4, &[(0.0, 32.0)], &snare)
    }

    /// Which of two dancers move `joint` at `time`.
    fn movers(fish: &mut Choreographer, joint: Joint, time: f32) -> [bool; 2] {
        [0, 1].map(|dancer| fish.target(dancer, joint, time) > 0.0)
    }

    #[test]
    fn dancers_change_figure_from_phrase_to_phrase() {
        let mut fish = Choreographer::new(band().build(), 2);
        // The first phrase is thin: one dancer on the kick, one on the
        // snare.
        assert_eq!(fish.figure_at(2.0).0, Figure::Together);
        assert_eq!(movers(&mut fish, Joint::Tail, 2.05), [true, false]);
        assert_eq!(fish.figure_at(2.0).0, Figure::Split);
        assert_eq!(movers(&mut fish, Joint::Head, 2.55), [false, true]);
        // The second has the guitar: everybody.
        assert_eq!(movers(&mut fish, Joint::Tail, 10.05), [true, true]);
        assert_eq!(movers(&mut fish, Joint::Head, 10.55), [true, true]);
        // The third is thin again: they trade bars.
        assert_eq!(fish.figure_at(18.0), (Figure::Trade, 1));
        assert_eq!(movers(&mut fish, Joint::Tail, 16.05), [true, false]);
        assert_eq!(movers(&mut fish, Joint::Head, 16.55), [true, false]);
        assert_eq!(movers(&mut fish, Joint::Tail, 18.05), [false, true]);

        fish.style.figures = false;
        assert_eq!(movers(&mut fish, Joint::Tail, 2.05), [true, true]);
        assert_eq!(movers(&mut fish, Joint::Tail, 18.05), [true, true]);
    }

    #[test]
    fn a_fill_is_passed_around_the_dancers() {
        let mut fish = Choreographer::new(band().build(), 2);
        // Three fast hits: head, tail, head, and a fish for each in turn.
        assert_eq!(movers(&mut fish, Joint::Head, 15.13), [true, false]);
        assert_eq!(movers(&mut fish, Joint::Tail, 15.26), [false, true]);
        assert_eq!(movers(&mut fish, Joint::Head, 15.38), [true, false]);
    }

    #[test]
    fn the_thinner_sections_are_danced_smaller() {
        // The guitar joins the drums in the second and fourth phrases, which
        // are twice as full as the first and third.
        let mut fish = Choreographer::new(band().build(), 1);
        fish.style.section_dynamics = 0.5;
        // On the first beat of a bar, a kick in each.
        let thin = fish.target(0, Joint::Tail, 2.05);
        let full = fish.target(0, Joint::Tail, 10.05);
        assert_eq!(full, 1.0);
        assert!((thin - 0.75).abs() < 1e-6, "half as full, at half dynamics");
        assert_eq!(fish.intensity_at(2.0), 0.5);
        assert_eq!(fish.intensity_at(10.0), 1.0);
        // The snare is scaled the same way.
        let (thin, full) = (
            fish.target(0, Joint::Head, 2.55),
            fish.target(0, Joint::Head, 10.55),
        );
        assert!((thin / full - 0.75).abs() < 1e-6);

        fish.style.section_dynamics = 0.0;
        assert_eq!(fish.target(0, Joint::Tail, 2.05), 1.0);
    }

    #[test]
    fn singing_is_not_scaled_by_the_section() {
        let song = band().part("lead", 0.4, &[(0.0, 32.0)], &[]).build();
        let mut fish = Choreographer::new(song, 1);
        fish.style.section_dynamics = 1.0;
        assert_eq!(fish.target(0, Joint::Head, 2.0), 1.0);
    }

    #[test]
    fn one_burst_does_not_make_the_rest_of_the_song_look_thin() {
        // Nine phrases as full as each other, and one twice as full.
        let mut fullness = vec![1.0; 9];
        fullness.push(2.0);
        let intensity = intensities(&fullness);
        assert_eq!(intensity[0], 1.0);
        assert_eq!(intensity[9], 1.0);
        assert_eq!(intensities(&[0.0, 0.0]), [1.0, 1.0]);
    }

    #[test]
    fn a_fish_dancing_on_its_own_makes_every_move() {
        // The lead sings through the thin first phrase, which leaves one
        // dancer: nothing to split.
        let song = band().part("lead", 0.4, &[(0.0, 8.0)], &[]).build();
        let mut fish = Choreographer::new(song, 2);
        assert!(fish.target(1, Joint::Tail, 2.05) > 0.0);
        assert!(fish.target(1, Joint::Head, 2.55) > 0.0);
    }
}
