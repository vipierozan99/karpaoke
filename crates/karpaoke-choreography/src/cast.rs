//! Deciding which fish takes which part of the song.

use crate::analysis::Analysis;

/// Parts that are sung. A fish follows these with its mouth by loudness;
/// every other part it mouths note by note.
const VOICES: [&str; 3] = ["lead", "vocals", "backing"];
/// The voice parts a lead singer takes, in order of preference. "vocals" is
/// every voice together, used when the worker has not split lead from
/// backing.
const LEAD_VOICES: [&str; 2] = ["lead", "vocals"];
const BACKING_VOICE: &str = "backing";
/// Every voice in the song together.
const WHOLE_VOICE: &str = "vocals";
/// Instruments a fish can mouth along to.
const INSTRUMENTS: [&str; 4] = ["guitar", "piano", "bass", "other"];
const DRUMS: &str = "drums";
/// What a rhythm fish mouths, and what sizes its dancing.
const RHYTHM_SINGS: &str = "snare";
const RHYTHM_ACCENT: &str = "kick";

/// Whether the named part is a voice.
pub fn is_voice(part: &str) -> bool {
    VOICES.contains(&part)
}

/// Whether the named part is an instrument a fish can mouth along to.
pub fn is_instrument(part: &str) -> bool {
    INSTRUMENTS.contains(&part)
}

/// Whether the named part is the main voice of the song.
pub fn is_lead_voice(part: &str) -> bool {
    LEAD_VOICES.contains(&part)
}

/// What one fish does in the song.
#[derive(Clone, Debug, PartialEq)]
pub struct Role {
    /// The parts the fish sings, in order of preference. At any moment it
    /// sings the first one that is playing, and dances if none is.
    pub sings: Vec<String>,
    /// The part whose hits decide how big its dance moves are.
    pub accent: String,
}

impl Role {
    /// A fish that sings only `part`.
    pub fn of(part: &str) -> Self {
        let rhythm = part == RHYTHM_SINGS || part == RHYTHM_ACCENT || part == "hihat";
        Self {
            sings: vec![part.into()],
            accent: if rhythm { RHYTHM_ACCENT } else { DRUMS }.into(),
        }
    }

    /// The part the fish is there for.
    pub fn main_part(&self) -> Option<&str> {
        self.sings.first().map(String::as_str)
    }
}

/// Give each of `fish_count` fish a role, from what is in the song.
///
/// The roles go out in this order: the lead voice, the backing voices, the
/// rhythm, then the instruments from loudest to quietest. A song with no
/// voice starts from its loudest instrument instead. A fish on its own
/// sings every voice, lead and backing alike.
///
/// When there are more fish than roles, the extra fish join the backing
/// voices if the song has them, and otherwise double the other roles in
/// turn, leaving the lead on its own.
///
/// Parts that no fish has as its main part are shared out among the fish
/// other than the lead, as something to sing when their own part rests. A
/// fish whose own part is a voice only takes them up where the song features
/// them.
pub fn auto(analysis: &Analysis, fish_count: usize) -> Vec<Role> {
    let present = |part: &str| analysis.part(part).is_some();
    let backing = present(BACKING_VOICE);
    let lead = if fish_count < 2 && present(WHOLE_VOICE) {
        // A fish on its own sings for everybody.
        Some(WHOLE_VOICE)
    } else {
        LEAD_VOICES.into_iter().find(|part| present(part))
    };
    let mut instruments: Vec<&str> = INSTRUMENTS.into_iter().filter(|p| present(p)).collect();
    // Loudest first; the fixed order above breaks ties.
    instruments.sort_by(|a, b| {
        let presence = |part: &str| analysis.part(part).map_or(0.0, |p| p.presence);
        presence(b).total_cmp(&presence(a))
    });

    let mut mains: Vec<&str> = Vec::new();
    mains.extend(lead);
    if backing {
        mains.push(BACKING_VOICE);
    }
    if lead.is_none() {
        // No voice: the loudest instrument fronts the band.
        mains.extend(instruments.first());
    }
    if present(RHYTHM_SINGS) || present(RHYTHM_ACCENT) {
        mains.push(RHYTHM_SINGS);
    }
    for instrument in &instruments {
        if !mains.contains(instrument) {
            mains.push(instrument);
        }
    }
    if mains.is_empty() {
        // Nothing found in the song: every fish just keeps time.
        return vec![
            Role {
                sings: Vec::new(),
                accent: DRUMS.into()
            };
            fish_count
        ];
    }

    let mut roles: Vec<Role> = mains
        .iter()
        .take(fish_count)
        .map(|part| Role::of(part))
        .collect();
    // The roles extra fish double, in turn.
    let doubled: Vec<&str> = if backing {
        vec![BACKING_VOICE]
    } else if mains.len() > 1 {
        mains[1..].to_vec()
    } else {
        mains.clone()
    };
    let mut next = 0;
    while roles.len() < fish_count {
        roles.push(Role::of(doubled[next % doubled.len()]));
        next += 1;
    }

    // Share out what nobody took, so a resting fish has something to pick up.
    let spare: Vec<&str> = mains
        .iter()
        .skip(fish_count)
        .copied()
        .filter(|part| *part != RHYTHM_SINGS)
        .collect();
    let support: Vec<usize> = (0..roles.len())
        .filter(|&fish| !roles[fish].main_part().is_some_and(is_lead_voice))
        .collect();
    if !support.is_empty() {
        for (turn, part) in spare.into_iter().enumerate() {
            roles[support[turn % support.len()]].sings.push(part.into());
        }
    }
    roles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::testing::Song;

    const ALL: &[(f32, f32)] = &[(0.0, 10.0)];

    fn mains(roles: &[Role]) -> Vec<&str> {
        roles.iter().map(|role| role.main_part().unwrap()).collect()
    }

    /// Voice, guitar louder than bass, and drums.
    fn band() -> Analysis {
        Song::new(10)
            .part("vocals", 0.4, ALL, &[])
            .part("guitar", 0.5, ALL, &[])
            .part("bass", 0.3, ALL, &[])
            .part("drums", 0.4, ALL, &[])
            .part("snare", 0.4, ALL, &[])
            .part("kick", 0.4, ALL, &[])
            .build()
    }

    #[test]
    fn one_fish_is_the_singer() {
        let roles = auto(&band(), 1);
        assert_eq!(mains(&roles), ["vocals"]);
        // The lead does not pick up other parts; it dances between phrases.
        assert_eq!(roles[0].sings, ["vocals"]);
    }

    #[test]
    fn more_fish_add_rhythm_then_instruments_by_loudness() {
        assert_eq!(
            mains(&auto(&band(), 4)),
            ["vocals", "snare", "guitar", "bass"]
        );
    }

    #[test]
    fn the_rhythm_fish_dances_to_the_kick() {
        let roles = auto(&band(), 2);
        assert_eq!(roles[1].sings[0], "snare");
        assert_eq!(roles[1].accent, "kick");
        assert_eq!(roles[0].accent, "drums");
    }

    #[test]
    fn parts_nobody_took_are_shared_among_the_supporting_fish() {
        let roles = auto(&band(), 2);
        // Guitar and bass have no fish of their own; the rhythm fish picks
        // them up, the singer does not.
        assert_eq!(roles[0].sings, ["vocals"]);
        assert_eq!(roles[1].sings, ["snare", "guitar", "bass"]);
    }

    #[test]
    fn backing_voices_come_second_and_take_the_extra_fish() {
        let song = Song::new(10)
            .part("lead", 0.4, ALL, &[])
            .part("backing", 0.2, ALL, &[])
            .part("vocals", 0.5, ALL, &[])
            .build();
        // "lead" is preferred to the unsplit "vocals".
        assert_eq!(mains(&auto(&song, 3)), ["lead", "backing", "backing"]);
    }

    #[test]
    fn a_lone_fish_sings_lead_and_backing_alike() {
        let song = Song::new(10)
            .part("lead", 0.4, ALL, &[])
            .part("backing", 0.2, ALL, &[])
            .part("vocals", 0.5, ALL, &[])
            .build();
        assert_eq!(auto(&song, 1)[0].sings, ["vocals"]);
    }

    #[test]
    fn extra_fish_double_the_supporting_roles_when_there_is_no_backing() {
        assert_eq!(
            mains(&auto(&band(), 6)),
            ["vocals", "snare", "guitar", "bass", "snare", "guitar"]
        );
    }

    #[test]
    fn with_no_voice_the_loudest_instrument_leads() {
        let song = Song::new(10)
            .part("bass", 0.6, ALL, &[])
            .part("guitar", 0.2, ALL, &[])
            .part("snare", 0.4, ALL, &[])
            .build();
        assert_eq!(mains(&auto(&song, 3)), ["bass", "snare", "guitar"]);
    }

    #[test]
    fn an_empty_song_still_gets_fish_that_keep_time() {
        let roles = auto(&Song::new(10).build(), 2);
        assert_eq!(roles.len(), 2);
        assert!(roles[0].sings.is_empty());
    }
}
