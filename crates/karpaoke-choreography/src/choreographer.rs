//! Where each joint of each fish should be at each moment of a song.
//!
//! Every fish has a role: the parts it sings, in order of preference. While
//! one of them is playing the fish sings it: head out, mouth following the
//! part. Otherwise it dances: head back against the plaque and nodding on
//! each bar, tail flapping on each beat.
//!
//! The beat sets when a body moves; the drums set how far. A beat with a
//! hard hit on it gets the full movement, a beat with none gets a small one,
//! so the fish keep time through a drum break without thrashing.
//!
//! The fish also work as a group:
//!
//! - Voices come first. A fish whose part is an instrument only mouths it
//!   while no voice is singing.
//! - One singing fish has the spotlight and turns all the way out; the
//!   others turn part way.
//! - Neighbouring fish take turns at the big tail flap, so the row ripples
//!   instead of flapping as one.

use std::collections::HashMap;

use karpaoke_core::Joint;

use crate::analysis::{Analysis, Part};
use crate::cast::{self, Role};

/// How close a downbeat must be to a beat to be that beat, in seconds. The
/// tracker reports both on the same grid, so this only absorbs rounding.
const SAME_BEAT_SECS: f32 = 0.03;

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
    /// How long the mouth stays open on one note of an instrument.
    pub mouth_note_length: f32,
    /// Notes of an instrument less notable than this are not mouthed.
    pub mouth_note_salience: f32,

    /// How long before its part starts a fish begins turning its head out.
    pub head_turn_early: f32,
    /// How long after its part stops a fish keeps its head out.
    pub head_linger: f32,
    /// How far out a singing fish turns its head when another fish has the
    /// spotlight.
    pub head_support: f32,
    /// How far the head nods on the first beat of a bar while dancing, when
    /// the drums hit hard on it.
    pub head_nod: f32,
    /// How long a nod is held.
    pub head_nod_length: f32,

    /// How far the tail flaps on a beat while dancing, when the drums hit
    /// hard on it.
    pub tail_flap: f32,
    /// The same, while singing a voice.
    pub tail_flap_singing: f32,
    /// How long a flap is held.
    pub tail_flap_length: f32,
    /// How much of a flap is left on the beats where it is a neighbour's
    /// turn, as a fraction of the full flap. Only applies with several fish.
    pub tail_off_turn: f32,

    /// How much of a movement is left on a beat with no drum hit, as a
    /// fraction of the full movement.
    pub quiet_beat: f32,
    /// A drum hit counts towards a beat if it lands within this long of it.
    pub accent_window: f32,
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
            // Just longer than the default servo takes to open fully.
            mouth_note_length: 0.16,
            mouth_note_salience: 0.45,
            head_turn_early: 0.25,
            head_linger: 0.3,
            head_support: 0.6,
            head_nod: 0.5,
            head_nod_length: 0.2,
            tail_flap: 1.0,
            tail_flap_singing: 0.3,
            // Long enough for the default servo to finish the swing; a shorter
            // flap turns back part way.
            tail_flap_length: 0.18,
            tail_off_turn: 0.5,
            quiet_beat: 0.4,
            accent_window: 0.06,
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
    /// For each accent part in use, how hard it hits on each beat, from 0.0
    /// (no hit) to 1.0. Worked out with the window in `accents_window`.
    accents: HashMap<String, Vec<f32>>,
    accents_window: f32,
}

impl Choreographer {
    /// A choreographer for `fish_count` fish, cast automatically from what
    /// is in the song.
    pub fn new(analysis: Analysis, fish_count: usize) -> Self {
        let beats = mark_beats(&analysis);
        let cast = cast::auto(&analysis, fish_count);
        Self {
            analysis,
            style: Style::default(),
            cast,
            beats,
            accents: HashMap::new(),
            accents_window: f32::NAN,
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
        self.refresh_accents();
        let position = match joint {
            Joint::Mouth => self.mouth(fish, time),
            Joint::Head => self.head(fish, time),
            Joint::Tail => self.tail(fish, time),
        };
        position.clamp(0.0, 1.0)
    }

    /// The part fish number `fish` is singing at `time`, if it is singing.
    pub fn singing(&self, fish: usize, time: f32) -> Option<&str> {
        let voice_heard = self.voice_heard(time);
        self.cast
            .get(fish)?
            .sings
            .iter()
            .map(String::as_str)
            .find(|name| {
                // Instruments give way to voices.
                (cast::is_voice(name) || !voice_heard)
                    && self.part(name).is_some_and(|part| self.playing(part, time))
            })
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

    /// Whether any voice in the song is singing at `time`, whether or not a
    /// fish has it.
    fn voice_heard(&self, time: f32) -> bool {
        self.analysis
            .present_parts()
            .any(|(name, part)| cast::is_voice(name) && self.playing(part, time))
    }

    fn mouth(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        let Some(name) = self.singing(fish, time) else {
            return 0.0;
        };
        if cast::is_voice(name) {
            let level = self.analysis.level(name, time);
            let range = (style.mouth_open_level - style.mouth_closed_level).max(f32::EPSILON);
            let open = ((level - style.mouth_closed_level) / range).clamp(0.0, 1.0);
            return open.powf(style.mouth_curve);
        }

        // An instrument: open on each notable note, wider for a sharper one.
        let note = self.part(name).and_then(|part| part.event_before(time));
        match note {
            Some(note)
                if note.salience >= style.mouth_note_salience
                    && time - note.time < style.mouth_note_length =>
            {
                0.5 + 0.5 * note.strength
            }
            _ => 0.0,
        }
    }

    fn head(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        if self.singing(fish, time).is_some() {
            return if self.spotlight(time) == Some(fish) {
                1.0
            } else {
                style.head_support
            };
        }
        match self.beat_before(time) {
            Some((index, beat)) if beat.downbeat && time - beat.time < style.head_nod_length => {
                style.head_nod * self.size(fish, index)
            }
            _ => 0.0,
        }
    }

    fn tail(&self, fish: usize, time: f32) -> f32 {
        let style = &self.style;
        // A fish singing a voice keeps its tail quiet. One mouthing an
        // instrument is still part of the dance.
        let mut reach = if self.singing(fish, time).is_some_and(cast::is_voice) {
            style.tail_flap_singing
        } else {
            style.tail_flap
        };
        match self.beat_before(time) {
            Some((index, beat)) if time - beat.time < style.tail_flap_length => {
                // With several fish, odd and even ones take alternate beats.
                if self.cast.len() > 1 && (index + fish) % 2 == 1 {
                    reach *= style.tail_off_turn;
                }
                reach * self.size(fish, index)
            }
            _ => 0.0,
        }
    }

    /// How big a movement by `fish` on beat number `beat` is, as a fraction
    /// of the full movement.
    fn size(&self, fish: usize, beat: usize) -> f32 {
        let accent = self
            .accents
            .get(&self.cast[fish].accent)
            .and_then(|accents| accents.get(beat))
            .copied()
            .unwrap_or(0.0);
        let quiet = self.style.quiet_beat;
        quiet + (1.0 - quiet) * accent
    }

    /// The most recent beat at or before `time`, with its number.
    fn beat_before(&self, time: f32) -> Option<(usize, Beat)> {
        let after = self.beats.partition_point(|beat| beat.time <= time);
        let index = after.checked_sub(1)?;
        Some((index, self.beats[index]))
    }

    /// Work out how hard each accent part in use hits on each beat, if the
    /// cast or the style has changed since this was last done.
    fn refresh_accents(&mut self) {
        let window = self.style.accent_window;
        if self.accents_window != window {
            self.accents.clear();
            self.accents_window = window;
        }
        for role in &self.cast {
            if self.accents.contains_key(&role.accent) {
                continue;
            }
            let part = self.analysis.part(&role.accent);
            let accents = self
                .beats
                .iter()
                .map(|beat| {
                    part.and_then(|part| part.strongest_near(beat.time, window))
                        .map_or(0.0, |hit| hit.strength)
                })
                .collect();
            self.accents.insert(role.accent.clone(), accents);
        }
    }
}

/// Pair each beat with whether it starts a bar.
fn mark_beats(analysis: &Analysis) -> Vec<Beat> {
    let downbeats = &analysis.beats.downbeats;
    analysis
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
        Choreographer::new(song(), 1)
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
        assert_eq!(fish.target(0, Joint::Head, 3.0), 1.0);
        assert_eq!(fish.target(0, Joint::Head, 4.2), 1.0);
        // Well clear of the phrase and of any nod.
        assert_eq!(fish.target(0, Joint::Head, 6.3), 0.0);
    }

    #[test]
    fn tail_flaps_on_each_beat_and_rests_between() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Tail, 5.05), 1.0);
        assert_eq!(fish.target(0, Joint::Tail, 5.3), 0.0);
        assert_eq!(fish.target(0, Joint::Tail, 5.55), 1.0);
    }

    #[test]
    fn a_drum_hit_off_the_beat_moves_nothing() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Tail, 6.3), 0.0);
    }

    #[test]
    fn tail_keeps_time_but_flaps_less_without_drums() {
        let mut fish = solo();
        // Beat at 8.5 s, after the drums stop.
        assert_eq!(fish.target(0, Joint::Tail, 8.55), 0.4);
    }

    #[test]
    fn tail_flaps_less_while_singing() {
        let mut fish = solo();
        assert_eq!(fish.target(0, Joint::Tail, 3.05), 0.3);
    }

    #[test]
    fn head_nods_on_the_first_beat_of_a_bar_while_dancing() {
        let mut fish = solo();
        // Bar starts at 6.0 s; 6.5 s is an ordinary beat.
        assert_eq!(fish.target(0, Joint::Head, 6.05), 0.5);
        assert_eq!(fish.target(0, Joint::Head, 6.55), 0.0);
    }

    #[test]
    fn widening_the_accent_window_marks_the_beats_again() {
        let mut fish = solo();
        // Beat at 7.5 s has no hit within the default window.
        assert_eq!(fish.target(0, Joint::Tail, 7.55), 0.4);
        // A window wide enough to reach the hit at 7.0 s.
        fish.style.accent_window = 0.6;
        assert_eq!(fish.target(0, Joint::Tail, 7.55), 1.0);
    }

    /// Fish 0 sings the voice, fish 1 the guitar.
    fn duo() -> Choreographer {
        let mut fish = Choreographer::new(song(), 2);
        fish.set_cast(vec![Role::of("vocals"), Role::of("guitar")]);
        fish
    }

    #[test]
    fn an_instrument_fish_mouths_its_notes() {
        let mut fish = duo();
        // Guitar note at 6.1 s, no voice singing.
        assert_eq!(fish.singing(1, 6.15), Some("guitar"));
        assert_eq!(fish.target(1, Joint::Mouth, 6.15), 1.0);
        assert_eq!(fish.target(1, Joint::Mouth, 6.4), 0.0);
        assert_eq!(fish.target(1, Joint::Head, 6.15), 1.0);
    }

    #[test]
    fn an_instrument_fish_gives_way_while_a_voice_sings() {
        let mut fish = duo();
        assert_eq!(fish.singing(0, 3.0), Some("vocals"));
        assert_eq!(fish.singing(1, 3.0), None);
        // It dances instead: no nod is due at 3.3 s, so the head is back.
        assert_eq!(fish.target(1, Joint::Head, 3.3), 0.0);
    }

    #[test]
    fn a_fish_falls_back_to_the_next_part_it_can_sing() {
        let mut fish = Choreographer::new(song(), 1);
        fish.set_cast(vec![Role {
            sings: vec!["vocals".into(), "guitar".into()],
            accent: "drums".into(),
        }]);
        assert_eq!(fish.singing(0, 3.0), Some("vocals"));
        assert_eq!(fish.singing(0, 6.0), Some("guitar"));
    }

    #[test]
    fn the_lead_voice_has_the_spotlight_and_other_singers_turn_part_way() {
        let song = Song::new(10)
            .part("lead", 0.3, &[(2.0, 4.0)], &[])
            .part("backing", 0.5, &[(2.0, 6.0)], &[])
            .build();
        let mut fish = Choreographer::new(song, 2);
        assert_eq!(fish.spotlight(3.0), Some(0));
        assert_eq!(fish.target(0, Joint::Head, 3.0), 1.0);
        assert_eq!(fish.target(1, Joint::Head, 3.0), 0.6);
        // Once the lead rests, the backing fish has it.
        assert_eq!(fish.spotlight(5.0), Some(1));
        assert_eq!(fish.target(1, Joint::Head, 5.0), 1.0);
    }

    #[test]
    fn neighbouring_fish_take_turns_at_the_big_flap() {
        let mut fish = duo();
        // Beats at 5.0 s (number 10) and 5.5 s (number 11), both dancing.
        assert_eq!(fish.target(0, Joint::Tail, 5.05), 1.0);
        assert_eq!(fish.target(1, Joint::Tail, 5.05), 0.5);
        assert_eq!(fish.target(0, Joint::Tail, 5.55), 0.5);
        assert_eq!(fish.target(1, Joint::Tail, 5.55), 1.0);
    }

    #[test]
    fn a_rhythm_fish_sizes_its_dancing_by_the_kick() {
        let mut fish = Choreographer::new(song(), 1);
        fish.set_cast(vec![Role::of("snare")]);
        assert_eq!(fish.cast()[0].accent, "kick");
        // The kick is on the beat at 5.0 s.
        assert_eq!(fish.target(0, Joint::Tail, 5.05), 1.0);
    }

    #[test]
    fn a_fish_outside_the_cast_stays_at_rest() {
        let mut fish = solo();
        assert_eq!(fish.target(3, Joint::Tail, 5.05), 0.0);
    }
}
