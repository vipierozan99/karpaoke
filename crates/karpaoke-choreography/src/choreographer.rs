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

use std::collections::HashMap;

use karpaoke_core::Joint;

use crate::analysis::{Analysis, Part, level_at};
use crate::cast::{self, Role};
use crate::ensemble::{self, Figure};
use crate::rhythm::{self, Feel, Hit, Rhythm};

/// How close a downbeat must be to a beat to be that beat, in seconds. The
/// tracker reports both on the same grid, so this only absorbs rounding.
const SAME_BEAT_SECS: f32 = 0.03;
/// A part's notable moment counts for a beat when it is this close to it.
const HIGHLIGHT_WINDOW_SECS: f32 = 0.08;
/// How much more a hit counts on the first beat of a bar.
const DOWNBEAT_WEIGHT: f32 = 1.25;
/// A beat is judged against this many beats either side of it: two bars
/// each way in common time.
const HIGHLIGHT_REACH_BEATS: usize = 8;
/// A beat that outweighs its surroundings by this much gets the full bump.
/// One that only just stands out gets half of it.
const FULL_STANDOUT: f32 = 0.5;
/// When hits come faster than a move can be held, each move is cut to this
/// share of the time to the next hit, so the joint comes back between them
/// and a roll reads as separate hits.
const PULSE_SHARE: f32 = 0.6;
/// A phrase can be split between kick and snare when each plays at least
/// this many hits in it.
const SPLIT_MIN_HITS: usize = 2;
/// How far, in seconds, a hit on the first beat of a bar can come before the
/// beat itself and still be counted in that bar.
const BAR_SLACK_SECS: f32 = 0.06;
/// Parts cut out of another part. Counting them as well would count the
/// drums and the voice twice.
pub(crate) const DERIVED_PARTS: [&str; 5] = ["kick", "snare", "hihat", "lead", "backing"];

/// The numbers that shape the movement. All times are in seconds, all
/// positions are fractions of a joint's travel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Voice level at which the mouth starts to open. Below it, the mouth is
    /// shut.
    pub mouth_closed_level: f32,
    /// Voice level at which the mouth is fully open.
    pub mouth_open_level: f32,
    /// Bends the mouth's response to a voice. Below 1.0, quiet singing opens
    /// the mouth more than its loudness alone would.
    pub mouth_curve: f32,
    /// The mouth follows a voice's loudness averaged over this long, so it
    /// shapes syllables without chattering.
    pub mouth_smoothing: f32,

    /// How long before its part starts a fish begins turning its head out.
    pub head_turn_early: f32,
    /// How long after its part stops a fish keeps its head out.
    pub head_linger: f32,
    /// How far out a singing fish turns its head when another fish has the
    /// spotlight.
    pub head_support: f32,
    /// How far the head nods on a full-strength snare hit while dancing. In
    /// a song with no snare it nods on the first beat of each bar instead.
    pub head_nod: f32,
    /// Snare hits closer together than this are too fast for the head
    /// alone: the head takes one, the tail the next, and so on.
    pub head_fastest: f32,
    /// How long a nod or a bump is held.
    pub head_nod_length: f32,
    /// How far the head dips back on a highlight of the song while it is
    /// turned out to sing, as a share of how far out it is.
    pub head_bump: f32,
    /// How far a beat must outweigh the heaviest beats around it to be a
    /// highlight, as a fraction of their weight. A beat weighs more the more
    /// parts land a notable moment on it.
    pub head_bump_standout: f32,

    /// How far the tail flaps on a full-strength kick while dancing.
    pub tail_flap: f32,
    /// The same, while singing a voice.
    pub tail_flap_singing: f32,
    /// How long a flap is held.
    pub tail_flap_length: f32,
    /// A drum hit outside the groove moves the fish if it is at least this
    /// notable. A hit in the groove always does.
    pub hit_salience: f32,
    /// How many beats the fish hold still after the hits that bring the
    /// drums in following a rest, so those hits stand on their own.
    pub entry_breath: f32,
    /// How big the move is for a hit in the weakest place in the bar, a
    /// quarter of a beat, as a fraction of one on the first beat.
    pub soft_hit: f32,

    /// How big the moves are in a song with no drums, where the fish keep
    /// time with the beat instead, as a fraction of the full movement.
    pub quiet_beat: f32,
    /// Whether the dancing fish change figure from phrase to phrase and
    /// pass fills around. Without it they all make every move.
    pub figures: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            mouth_closed_level: 0.05,
            // A straight line from shut to wide. On the benchmark song this
            // moved the mouth more than a curve that opens early, which held
            // it near wide for almost half the singing.
            mouth_open_level: 1.0,
            mouth_curve: 1.0,
            mouth_smoothing: 0.12,
            head_turn_early: 0.25,
            head_linger: 0.3,
            head_support: 0.6,
            head_nod: 0.5,
            head_nod_length: 0.2,
            head_fastest: 0.3,
            head_bump: 0.5,
            // On the test songs this picks a beat every two to six bars,
            // mostly where a phrase or a section starts.
            head_bump_standout: 0.1,
            tail_flap: 1.0,
            tail_flap_singing: 0.3,
            // Long enough for the default servo to finish the swing; a shorter
            // flap turns back part way.
            tail_flap_length: 0.18,
            hit_salience: 0.3,
            soft_hit: 0.7,
            entry_breath: 2.0,
            quiet_beat: 0.4,
            figures: true,
        }
    }
}

/// A beat of the song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    /// Seconds from the start of the song.
    pub time: f32,
    /// Whether this is the first beat of a bar.
    pub downbeat: bool,
}

pub struct Choreographer {
    analysis: Analysis,
    pub style: Style,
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
    /// When each bar starts, in seconds.
    bars: Vec<f32>,
}

impl Choreographer {
    /// A choreographer for `fish_count` fish, cast automatically from what
    /// is in the song.
    pub fn new(analysis: Analysis, fish_count: usize) -> Self {
        let beats = mark_beats(&analysis);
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
            bars: beats
                .iter()
                .filter(|beat| beat.downbeat)
                .map(|beat| beat.time)
                .collect(),
            analysis,
            style: Style::default(),
            cast,
            beats,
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
    }

    /// Cast `fish_count` fish automatically, replacing the current roles.
    pub fn cast_automatically(&mut self, fish_count: usize) {
        self.cast = cast::auto(&self.analysis, fish_count);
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
        let position = match joint {
            Joint::Mouth => self.mouth(fish, time),
            Joint::Head => self.head(fish, time),
            Joint::Tail => self.tail(fish, time),
        };
        position.clamp(0.0, 1.0)
    }

    /// The part fish number `fish` is singing at `time`, if it is singing.
    pub fn singing(&self, fish: usize, time: f32) -> Option<&str> {
        self.cast
            .get(fish)?
            .sings
            .iter()
            .map(String::as_str)
            .find(|name| self.part(name).is_some_and(|part| self.playing(part, time)))
    }

    /// The fish that has the spotlight at `time`: the lead voice if one is
    /// singing, otherwise the singing fish whose part is loudest in the
    /// song. The lower-numbered fish wins a tie.
    pub fn spotlight(&self, time: f32) -> Option<usize> {
        let singers =
            (0..self.cast.len()).filter_map(|fish| Some((fish, self.singing(fish, time)?)));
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
        let beat = self
            .beat_before(time)
            .filter(|(_, beat)| time - beat.time < style.head_nod_length);
        let highlight = beat.map_or(0.0, |(index, _)| self.highlights[index]);

        if self.singing(fish, time).is_some() {
            let out = if self.spotlight(time) == Some(fish) {
                1.0
            } else {
                style.head_support
            };
            // Turned out to sing, it still marks the song's highlights: a
            // dip back towards the plaque, as deep as the highlight is big.
            return out * (1.0 - style.head_bump * highlight);
        }

        let Some(snare) = self.rhythm.head() else {
            // No snare to follow: mark the bars instead.
            return beat
                .filter(|(_, beat)| beat.downbeat)
                .map_or(0.0, |(_, beat)| {
                    style.head_nod * self.keeping_time(beat.time)
                });
        };
        // A run of fast hits is shared with the tail: the head takes the
        // first, the third and so on.
        let hit = self.pulse(snare, time, style.head_nod_length, |index| {
            self.place_in_run(snare, index).is_multiple_of(2)
                && self.joins(fish, Joint::Head, &snare[index])
        });
        match hit {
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
            if later - earlier.time >= self.style.head_fastest {
                break;
            }
            place += 1;
            later = earlier.time;
        }
        place
    }

    /// The hit among `hits` whose move is being held at `time`, going by
    /// the played hits that `counts` accepts by their number: the latest
    /// one, for `length` seconds or until the next is on its way.
    fn pulse(
        &self,
        hits: &[Hit],
        time: f32,
        length: f32,
        counts: impl Fn(usize) -> bool,
    ) -> Option<Hit> {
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

    fn tail(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        let length = style.tail_flap_length;
        // A singing fish keeps its tail quiet.
        let reach = if self.singing(fish, time).is_some() {
            style.tail_flap_singing
        } else {
            style.tail_flap
        };
        let beat = self
            .beat_before(time)
            .filter(|(_, beat)| time - beat.time < length);

        let (kick, snare) = (self.rhythm.tail(), self.rhythm.head());
        if kick.is_none() && snare.is_none() {
            // No drums to follow: mark the beats instead.
            return reach * beat.map_or(0.0, |(_, beat)| self.keeping_time(beat.time));
        }
        let size = |hit: Hit| if hit.accent { 1.0 } else { hit.size };
        let joins = |hit: &Hit| self.joins(fish, Joint::Tail, hit);
        let own = kick
            .and_then(|kick| self.pulse(kick, time, length, |index| joins(&kick[index])))
            .map(size);
        // The snare hits the head is too slow for.
        let for_head = snare.and_then(|snare| {
            self.pulse(snare, time, length, |index| {
                !self.place_in_run(snare, index).is_multiple_of(2) && joins(&snare[index])
            })
            .map(size)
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
        let (figure, bar) = self.figure_at(hit.time + BAR_SLACK_SECS);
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
        };
        if self.rhythm_for != Some(feel) {
            self.rhythm = Rhythm::read(&self.analysis, &self.beats, feel);
            self.rhythm_for = Some(feel);
            // A phrase can be split between the drums if it has both.
            let phrases = self.rhythm.phrases();
            let can_split: Vec<bool> = (0..phrases.len())
                .map(|phrase| {
                    let end = phrases.get(phrase + 1).copied().unwrap_or(f32::MAX);
                    [self.rhythm.tail(), self.rhythm.head()]
                        .into_iter()
                        .all(|drum| {
                            let played = drum.unwrap_or_default().iter().filter(|hit| {
                                hit.is_played() && phrases[phrase] <= hit.time && hit.time < end
                            });
                            played.count() >= SPLIT_MIN_HITS
                        })
                })
                .collect();
            self.figures = ensemble::figures(&self.analysis, phrases, &can_split);
        }
    }

    /// The drums of the song read as rhythm, as of the last call to
    /// [`Choreographer::target`].
    pub fn rhythm(&self) -> &Rhythm {
        &self.rhythm
    }

    /// Smooth the voices again if the style has changed.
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

/// How much of the band lands a notable moment on each beat: for every part
/// with a sound of its own, its most notable moment near the beat, counted
/// by how much of the song the part is. A beat the whole band hits together,
/// or where parts come back in after a stop, weighs most.
fn weigh_beats(analysis: &Analysis, beats: &[Beat]) -> Vec<f32> {
    beats
        .iter()
        .map(|beat| {
            let weight: f32 = analysis
                .present_parts()
                .filter(|(name, _)| !DERIVED_PARTS.contains(name))
                .filter_map(|(_, part)| {
                    let moment = part.most_notable_near(beat.time, HIGHLIGHT_WINDOW_SECS)?;
                    Some(part.presence * moment.salience)
                })
                .sum();
            // The first beat of a bar is where a hit matters most.
            if beat.downbeat {
                weight * DOWNBEAT_WEIGHT
            } else {
                weight
            }
        })
        .collect()
}

/// Pick the highlights among the beats: those that outweigh the heaviest
/// beats of the bars around them by at least `standout`, as a fraction, and
/// the beats either side. A groove that repeats has none, however hard it
/// hits; a band hit, or parts coming back in after a stop, is one.
///
/// Each beat is judged against the second heaviest of its surroundings, so
/// one highlight does not hide another a bar away.
fn pick_highlights(weights: &[f32], standout: f32) -> Vec<f32> {
    (0..weights.len())
        .map(|i| {
            let weight = weights[i];
            let from = i.saturating_sub(HIGHLIGHT_REACH_BEATS);
            let to = (i + 1 + HIGHLIGHT_REACH_BEATS).min(weights.len());
            let mut around: Vec<f32> = weights[from..i]
                .iter()
                .chain(&weights[i + 1..to])
                .copied()
                .collect();
            around.sort_by(|a, b| b.total_cmp(a));
            let usual = around.get(1).or(around.first()).copied().unwrap_or(0.0);
            let before = i.checked_sub(1).map_or(0.0, |i| weights[i]);
            let after = weights.get(i + 1).copied().unwrap_or(0.0);
            if weight <= 0.0 || weight <= before || weight < after {
                return 0.0;
            }
            // With silence all around, any hit stands out completely.
            let over = if usual > 0.0 {
                weight / usual - 1.0
            } else {
                f32::INFINITY
            };
            if over < standout {
                return 0.0;
            }
            0.5 + 0.5 * (over / FULL_STANDOUT).min(1.0)
        })
        .collect()
}

/// Pair each beat with whether it starts a bar.
fn mark_beats(analysis: &Analysis) -> Vec<Beat> {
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
    rhythm::mend_bars(&mut beats);
    beats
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
    fn even(mut fish: Choreographer) -> Choreographer {
        fish.style.soft_hit = 1.0;
        fish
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
        let mut fish = Choreographer::new(song, 1);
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
    fn a_fish_dancing_on_its_own_makes_every_move() {
        // The lead sings through the thin first phrase, which leaves one
        // dancer: nothing to split.
        let song = band().part("lead", 0.4, &[(0.0, 8.0)], &[]).build();
        let mut fish = Choreographer::new(song, 2);
        assert!(fish.target(1, Joint::Tail, 2.05) > 0.0);
        assert!(fish.target(1, Joint::Head, 2.55) > 0.0);
    }
}
