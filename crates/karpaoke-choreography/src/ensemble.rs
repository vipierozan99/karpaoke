//! How the fish that are dancing share the dance.
//!
//! Every dancing fish making every move at once is strong, and after a
//! verse of it there is nothing left to show. So the dancers change figure
//! from phrase to phrase: together where the song is at its fullest, and in
//! the phrases between either split, some on the kick and some on the
//! snare, or trading bars. A fill is passed around, one hit to each fish.

use crate::analysis::Analysis;
use crate::rhythm::Rhythm;

/// A phrase can be split between kick and snare when each plays at least
/// this many hits in it.
const SPLIT_MIN_HITS: usize = 2;
/// The figures the phrases between the full ones take in turn.
const QUIET_FIGURES: [Figure; 2] = [Figure::Split, Figure::Trade];

/// How the dancing fish share the dance through one phrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figure {
    /// Every dancer makes every move.
    Together,
    /// Every other dancer follows the kick with its tail, and the ones
    /// between follow the snare with their heads.
    Split,
    /// Every other dancer dances the first bar, the ones between the
    /// second, and so on.
    Trade,
}

impl Figure {
    /// A word for it, to show the user.
    pub fn name(self) -> &'static str {
        match self {
            Self::Together => "together",
            Self::Split => "split",
            Self::Trade => "trade",
        }
    }

    /// Whether the dancer numbered `rank` among the dancers makes a move of
    /// the tail (or else of the head) in the bar numbered `bar` in its
    /// phrase.
    pub(crate) fn includes(self, rank: usize, tail: bool, bar: usize) -> bool {
        match self {
            Self::Together => true,
            Self::Split => rank.is_multiple_of(2) == tail,
            Self::Trade => (rank + bar).is_multiple_of(2),
        }
    }
}

/// The figure for each phrase of the song.
pub(crate) fn figures(analysis: &Analysis, rhythm: &Rhythm) -> Vec<Figure> {
    let phrases = rhythm.phrases();
    // A phrase can be split between the drums if it has enough of both.
    let can_split: Vec<bool> = (0..phrases.len())
        .map(|phrase| {
            let end = phrases.get(phrase + 1).copied().unwrap_or(f32::MAX);
            [rhythm.tail(), rhythm.head()].into_iter().all(|drum| {
                let played = drum
                    .unwrap_or_default()
                    .iter()
                    .filter(|hit| hit.is_played() && phrases[phrase] <= hit.time && hit.time < end);
                played.count() >= SPLIT_MIN_HITS
            })
        })
        .collect();
    choose(analysis, phrases, &can_split)
}

/// The figure for each phrase, given when each starts and whether it has
/// both a kick and a snare to split the dancers between. The fuller half of
/// the phrases are danced together.
fn choose(analysis: &Analysis, phrases: &[f32], can_split: &[bool]) -> Vec<Figure> {
    let fullness = phrase_fullness(analysis, phrases);
    let mut sorted = fullness.clone();
    sorted.sort_by(f32::total_cmp);
    let middle = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);

    let mut quiet = QUIET_FIGURES.into_iter().cycle();
    fullness
        .iter()
        .zip(can_split)
        .map(|(&full, &can_split)| {
            if full >= middle {
                return Figure::Together;
            }
            match quiet.next() {
                Some(Figure::Split) if !can_split => Figure::Trade,
                Some(figure) => figure,
                None => Figure::Together,
            }
        })
        .collect()
}

/// How full each phrase is, given when each starts: see [`fullness`].
pub(crate) fn phrase_fullness(analysis: &Analysis, phrases: &[f32]) -> Vec<f32> {
    phrases
        .iter()
        .enumerate()
        .map(|(phrase, &start)| {
            let end = phrases
                .get(phrase + 1)
                .copied()
                .unwrap_or(analysis.duration);
            fullness(analysis, start, end)
        })
        .collect()
}

/// How much is going on between `start` and `end`: the loudness of every
/// part of the band added up, averaged over the stretch.
fn fullness(analysis: &Analysis, start: f32, end: f32) -> f32 {
    let rate = analysis.envelope_rate;
    analysis
        .own_parts()
        .map(|part| part.mean_level(rate, start, end))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::testing::Song;

    #[test]
    fn the_fuller_phrases_are_danced_together_and_the_rest_take_turns() {
        // Four phrases of eight seconds. The guitar joins the drums in the
        // second and the fourth.
        let song = Song::new(32)
            .part("drums", 0.4, &[(0.0, 32.0)], &[])
            .part("guitar", 0.4, &[(8.0, 16.0), (24.0, 32.0)], &[])
            .build();
        let phrases = [0.0, 8.0, 16.0, 24.0];
        assert_eq!(
            choose(&song, &phrases, &[true; 4]),
            [
                Figure::Split,
                Figure::Together,
                Figure::Trade,
                Figure::Together
            ]
        );
        // With only one drum to follow there is nothing to split.
        assert_eq!(
            choose(&song, &phrases, &[false; 4]),
            [
                Figure::Trade,
                Figure::Together,
                Figure::Trade,
                Figure::Together
            ]
        );
    }

    #[test]
    fn dancers_split_by_joint_or_trade_bars() {
        // Split: the first dancer has the tail, the second the head.
        assert!(Figure::Split.includes(0, true, 0));
        assert!(!Figure::Split.includes(0, false, 0));
        assert!(Figure::Split.includes(1, false, 3));
        // Trade: the first dancer has the first bar, the second the next.
        assert!(Figure::Trade.includes(0, true, 0) && Figure::Trade.includes(0, false, 0));
        assert!(!Figure::Trade.includes(1, true, 0));
        assert!(Figure::Trade.includes(1, true, 1));
    }
}
