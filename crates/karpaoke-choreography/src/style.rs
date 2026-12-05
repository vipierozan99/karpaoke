//! The settings that shape the movement.

use serde::{Deserialize, Serialize};

/// The numbers that shape the movement. All times are in seconds, all
/// positions are fractions of a joint's travel.
///
/// A setting missing from a saved style keeps its default.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// Bars faster than this many beats a minute are danced at half time:
    /// each drum moves the fish at most once in each half of the bar. Zero
    /// for never.
    pub half_time_above: f32,
    /// How much smaller the dancing is in the song's quieter sections. At
    /// 0.0 every section is danced the same; at 1.0 each move is scaled by
    /// how full its phrase is against the song's fullest, so a verse with
    /// half the band dances at half size. Singing is not scaled.
    pub section_dynamics: f32,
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
            // Most pop and dance music, up to about 130, keeps every hit;
            // punk, drum and bass and fast rock are halved.
            half_time_above: 145.0,
            // On the test songs most verses come out at 0.6 to 0.8 of the
            // fullest phrases and intros at about 0.3: this dances them at
            // about 80% and 50%, and an outro fading out at 30%.
            section_dynamics: 0.7,
        }
    }
}
