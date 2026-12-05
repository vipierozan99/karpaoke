//! Deciding which fish sings which voice of the song.

use serde::{Deserialize, Serialize};

use crate::analysis::Analysis;

/// The voice parts a lead singer takes, in order of preference. "vocals" is
/// every voice together, used when the worker has not split lead from
/// backing.
const LEAD_VOICES: [&str; 2] = ["lead", "vocals"];
const BACKING_VOICE: &str = "backing";
/// Every voice in the song together.
const WHOLE_VOICE: &str = "vocals";
/// The parts a fish can be given: the voices. Everything else in the song
/// is danced to, not sung.
pub const CASTABLE: [&str; 3] = ["lead", "vocals", "backing"];

/// Whether the named part is the main voice of the song.
pub fn is_lead_voice(part: &str) -> bool {
    LEAD_VOICES.contains(&part)
}

/// What one fish does in the song.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Role {
    /// The voices the fish sings, in order of preference. At any moment it
    /// sings the first one that is playing, and dances if none is. A fish
    /// with none only dances.
    pub sings: Vec<String>,
}

impl Role {
    /// A fish that sings only `part`.
    pub fn of(part: &str) -> Self {
        Self {
            sings: vec![part.into()],
        }
    }

    /// A fish that only dances.
    pub fn dancer() -> Self {
        Self::default()
    }

    /// The part the fish is there for.
    pub fn main_part(&self) -> Option<&str> {
        self.sings.first().map(String::as_str)
    }
}

/// Give each of `fish_count` fish a role, from what is in the song.
///
/// The first fish sings the lead voice and every other fish the backing
/// voices. A fish on its own sings every voice, lead and backing alike. All
/// of them dance whenever they are not singing, and a fish with nothing to
/// sing, because the song has no backing voices or no voice at all, dances
/// throughout.
pub fn auto(analysis: &Analysis, fish_count: usize) -> Vec<Role> {
    let present = |part: &str| analysis.part(part).is_some();
    let lead = if fish_count < 2 && present(WHOLE_VOICE) {
        // A fish on its own sings for everybody.
        Some(WHOLE_VOICE)
    } else {
        LEAD_VOICES.into_iter().find(|part| present(part))
    };
    let role = |part: Option<&str>| part.map_or_else(Role::dancer, Role::of);
    let backing = present(BACKING_VOICE).then_some(BACKING_VOICE);
    (0..fish_count)
        .map(|fish| role(if fish == 0 { lead } else { backing }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::testing::Song;

    const ALL: &[(f32, f32)] = &[(0.0, 10.0)];

    fn mains(roles: &[Role]) -> Vec<Option<&str>> {
        roles.iter().map(Role::main_part).collect()
    }

    #[test]
    fn the_first_fish_leads_and_the_rest_sing_backing() {
        let song = Song::new(10)
            .part("lead", 0.4, ALL, &[])
            .part("backing", 0.2, ALL, &[])
            .part("vocals", 0.5, ALL, &[])
            .part("snare", 0.4, ALL, &[])
            .build();
        // "lead" is preferred to the unsplit "vocals".
        assert_eq!(
            mains(&auto(&song, 4)),
            [
                Some("lead"),
                Some("backing"),
                Some("backing"),
                Some("backing")
            ]
        );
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
    fn with_no_backing_voices_the_other_fish_only_dance() {
        let song = Song::new(10)
            .part("vocals", 0.4, ALL, &[])
            .part("guitar", 0.5, ALL, &[])
            .part("snare", 0.4, ALL, &[])
            .build();
        assert_eq!(mains(&auto(&song, 3)), [Some("vocals"), None, None]);
    }

    #[test]
    fn a_song_with_no_voice_is_only_danced_to() {
        let song = Song::new(10)
            .part("bass", 0.6, ALL, &[])
            .part("snare", 0.4, ALL, &[])
            .build();
        assert_eq!(mains(&auto(&song, 2)), [None, None]);
    }
}
