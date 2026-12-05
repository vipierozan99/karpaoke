//! Finding the phrases of a song: the runs of bars that belong together.
//!
//! Most phrases are four bars long, but not all, and counting in fours from
//! the first bar goes wrong at the first phrase that is not. What marks a
//! new phrase is that something changes: a voice starts or stops, the drums
//! come in, the band gets louder. So each bar is scored by how much the mix
//! changes at its start, and the song is cut where that score is high, as
//! long as the cuts keep to four bars wherever they can.

use crate::analysis::Analysis;

/// The length a phrase is taken to have when nothing says otherwise.
const USUAL_BARS: usize = 4;
/// No phrase is shorter or longer than this, except the one the song stops
/// in, which can be a single bar.
const SHORTEST_BARS: usize = 2;
const LONGEST_BARS: usize = 7;
/// The change at a bar is measured between this many bars before it and
/// this many from it on.
const CHANGE_REACH_BARS: usize = 2;
/// A change scores 1.0 when it is as big as the one this share of the bars
/// fall below, so the score is against the song's own bigger changes and one
/// huge change does not make every other look small. In a song that changes
/// in fewer bars than that, it is against the biggest.
const BIG_CHANGE_SHARE: f32 = 0.9;
/// What a phrase of an unusual length costs, against the 1.0 that starting
/// on the biggest changes earns. Two or six bars is half a phrase out, and
/// commoner than an odd number.
const EVEN_LENGTH_COST: f32 = 0.6;
const ODD_LENGTH_COST: f32 = 1.0;

/// The bars that start a phrase, by number, given when each bar starts. The
/// first bar always does.
pub(crate) fn find(analysis: &Analysis, bar_starts: &[f32]) -> Vec<usize> {
    cut(&changes(analysis, bar_starts))
}

/// How much the mix changes at the start of each bar, from 0.0 to 1.0.
fn changes(analysis: &Analysis, bar_starts: &[f32]) -> Vec<f32> {
    let rate = analysis.envelope_rate;
    // How loud each part is in each bar.
    let bars: Vec<Vec<f32>> = bar_starts
        .iter()
        .enumerate()
        .map(|(bar, &start)| {
            let end = bar_starts
                .get(bar + 1)
                .copied()
                .unwrap_or(analysis.duration);
            analysis
                .present_parts()
                .filter(|(_, part)| !part.level.is_empty())
                .map(|(_, part)| {
                    let from = ((start * rate) as usize).min(part.level.len());
                    let to = ((end * rate) as usize).clamp(from, part.level.len());
                    let level = &part.level[from..to];
                    level.iter().sum::<f32>() / level.len().max(1) as f32
                })
                .collect()
        })
        .collect();
    let mean = |bars: &[Vec<f32>], part: usize| {
        bars.iter().map(|bar| bar[part]).sum::<f32>() / bars.len().max(1) as f32
    };
    let parts = bars.first().map_or(0, Vec::len);
    let raw: Vec<f32> = (0..bars.len())
        .map(|bar| {
            if bar == 0 {
                return 0.0;
            }
            let before = &bars[bar.saturating_sub(CHANGE_REACH_BARS)..bar];
            let after = &bars[bar..(bar + CHANGE_REACH_BARS).min(bars.len())];
            (0..parts)
                .map(|part| (mean(after, part) - mean(before, part)).abs())
                .sum()
        })
        .collect();

    let mut sorted = raw.clone();
    sorted.sort_by(f32::total_cmp);
    let at_share = (BIG_CHANGE_SHARE * sorted.len().saturating_sub(1) as f32) as usize;
    let biggest = sorted.last().copied().unwrap_or(0.0);
    let big = match sorted.get(at_share) {
        Some(&change) if change > f32::EPSILON => change,
        _ => biggest,
    };
    if big <= f32::EPSILON {
        return vec![0.0; raw.len()];
    }
    raw.iter().map(|change| (change / big).min(1.0)).collect()
}

/// Cut the bars into phrases so that they start on the biggest changes and
/// are of the usual length wherever they can be.
fn cut(changes: &[f32]) -> Vec<usize> {
    let bars = changes.len();
    let cost = |length: usize, ends_song: bool| {
        if length == USUAL_BARS || ends_song {
            // The song can stop partway through its last phrase.
            0.0
        } else if length.is_multiple_of(2) {
            EVEN_LENGTH_COST
        } else {
            ODD_LENGTH_COST
        }
    };
    // The best score for cutting the first `end` bars, and where the last
    // phrase of that cut starts.
    let mut best = vec![(f32::NEG_INFINITY, 0); bars + 1];
    best[0] = (0.0, 0);
    for end in 1..=bars {
        // The usual length first, so it wins when nothing tells them apart.
        let shortest = if end == bars { 1 } else { SHORTEST_BARS };
        let lengths = std::iter::once(USUAL_BARS).chain(shortest..=LONGEST_BARS);
        for length in lengths.filter(|&length| length <= end) {
            let start = end - length;
            let score = best[start].0 + changes[start] - cost(length, end == bars);
            if score > best[end].0 {
                best[end] = (score, start);
            }
        }
    }
    let mut starts = Vec::new();
    let mut end = bars;
    while end > 0 {
        end = best[end].1;
        starts.push(end);
    }
    starts.reverse();
    starts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::testing::Song;

    /// A bar every two seconds.
    fn bar_starts(bars: u32) -> Vec<f32> {
        (0..bars).map(|bar| bar as f32 * 2.0).collect()
    }

    #[test]
    fn with_nothing_to_go_by_phrases_are_four_bars() {
        let song = Song::new(36)
            .part("vocals", 0.5, &[(0.0, 36.0)], &[])
            .build();
        // Eighteen bars: four phrases and two bars over at the end.
        assert_eq!(find(&song, &bar_starts(18)), [0, 4, 8, 12, 16]);
    }

    #[test]
    fn a_phrase_starts_where_the_band_comes_in() {
        // The guitar plays alone for six bars, then the voice and the bass
        // join it.
        let song = Song::new(44)
            .part("guitar", 0.3, &[(0.0, 44.0)], &[])
            .part("vocals", 0.5, &[(12.0, 44.0)], &[])
            .part("bass", 0.3, &[(12.0, 44.0)], &[])
            .build();
        let starts = find(&song, &bar_starts(22));
        // Counting in fours from the top would put a phrase at bar 8.
        assert!(starts.contains(&6), "{starts:?}");
        assert_eq!(starts[starts.len() - 4..], [6, 10, 14, 18]);
    }

    #[test]
    fn one_big_change_in_the_middle_of_a_phrase_does_not_split_it() {
        // A part comes in two bars into the third phrase and nothing else
        // happens: the phrases after it move to follow it, but no bar is
        // made a phrase on its own.
        let song = Song::new(48)
            .part("guitar", 0.3, &[(0.0, 48.0)], &[])
            .part("vocals", 0.5, &[(20.0, 48.0)], &[])
            .build();
        let starts = find(&song, &bar_starts(24));
        let lengths: Vec<usize> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(lengths.iter().all(|&length| length >= 2), "{starts:?}");
        assert!(starts.contains(&10), "{starts:?}");
    }
}
