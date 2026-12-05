//! The highlights of a song: the beats where the band lands something
//! together that the beats around them do not have.

use crate::analysis::Analysis;
use crate::meter::Beat;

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

/// How much of the band lands a notable moment on each beat: for every part
/// with a sound of its own, its most notable moment near the beat, counted
/// by how much of the song the part is. A beat the whole band hits together,
/// or where parts come back in after a stop, weighs most.
pub(crate) fn weigh_beats(analysis: &Analysis, beats: &[Beat]) -> Vec<f32> {
    beats
        .iter()
        .map(|beat| {
            let weight: f32 = analysis
                .own_parts()
                .filter_map(|part| {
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
pub(crate) fn pick_highlights(weights: &[f32], standout: f32) -> Vec<f32> {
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
