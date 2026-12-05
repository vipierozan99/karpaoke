//! Following one listen of a song, to tell whether it was heard whole.
//!
//! A recording is only worth analysing if it holds the song from start to
//! end with nothing done to it on the way: no pause, no seek, no skip. This
//! module watches what the player reports and says when a listen starts,
//! and when it ends whether it was whole.

use crate::config::Recording;

/// A song, as the player describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The player's own name for the song, the same every time it plays.
    pub id: String,
    pub title: String,
    pub artist: String,
    /// Length in seconds.
    pub length: f32,
}

/// What the player reported at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    /// When, in seconds on a clock that only runs forwards.
    pub at: f64,
    /// The song loaded in the player, if any.
    pub track: Option<Track>,
    pub playing: bool,
    /// Seconds into the song.
    pub position: f32,
}

/// What the daemon should do about what was seen.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A song started from its beginning: start recording it.
    Started(Track),
    /// The listen that was being followed is over.
    Ended {
        track: Track,
        /// Whether the song was heard from start to end with nothing done
        /// to it on the way.
        whole: bool,
        /// Why it was not whole.
        spoilt_by: Option<&'static str>,
        /// The furthest the reported position ran ahead of and behind the
        /// clock, in seconds.
        strayed: (f32, f32),
    },
}

/// The listen being followed.
struct Listen {
    track: Track,
    /// When it was first seen, and the position reported then.
    first: (f64, f32),
    /// The position last reported.
    position: f32,
    /// The least and most the reported position has differed from where
    /// the clock says it should be.
    strayed: (f32, f32),
}

/// Follows the player from one report to the next.
pub struct Listener {
    settings: Recording,
    listen: Option<Listen>,
    /// The song that is loaded but not being followed: it was joined part
    /// way, or its listen was spoilt.
    ignoring: Option<String>,
}

impl Listener {
    pub fn new(settings: Recording) -> Self {
        Self {
            settings,
            listen: None,
            ignoring: None,
        }
    }

    /// Take in what the player reports now, and say what follows from it.
    pub fn observe(&mut self, seen: &Seen) -> Vec<Event> {
        let mut events = Vec::new();
        let edge = self.settings.edge_secs;
        let id = seen.track.as_ref().map(|track| track.id.as_str());

        if let Some(listen) = &mut self.listen {
            let reached_end = listen.position >= listen.track.length - edge;
            let same = id == Some(listen.track.id.as_str());
            // The same song from the top again counts as a new listen.
            let again = same && reached_end && seen.position < edge;
            let spoilt_by = if !same || again {
                (!reached_end).then_some("skipped before the end")
            } else if !seen.playing {
                Some("paused")
            } else {
                let expected = listen.first.1 + (seen.at - listen.first.0) as f32;
                let off = seen.position - expected;
                listen.strayed = (listen.strayed.0.min(off), listen.strayed.1.max(off));
                listen.position = seen.position;
                (off.abs() > self.settings.seek_secs).then_some("seek")
            };
            if !same || again || spoilt_by.is_some() {
                let listen = self.listen.take().expect("checked above");
                // A song spoilt part way is left alone until it comes round
                // again.
                self.ignoring = (same && !again).then(|| listen.track.id.clone());
                events.push(Event::Ended {
                    whole: spoilt_by.is_none(),
                    spoilt_by,
                    strayed: listen.strayed,
                    track: listen.track,
                });
            }
        }

        if self.ignoring.as_deref() != id {
            self.ignoring = None;
        }
        if self.listen.is_none()
            && self.ignoring.is_none()
            && let Some(track) = &seen.track
        {
            if seen.playing && seen.position < edge {
                self.listen = Some(Listen {
                    track: track.clone(),
                    first: (seen.at, seen.position),
                    position: seen.position,
                    strayed: (0.0, 0.0),
                });
                events.push(Event::Started(track.clone()));
            } else if seen.position >= edge {
                // Joined part way through: wait for the next song.
                self.ignoring = Some(track.id.clone());
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: id.into(),
            artist: "someone".into(),
            length: 100.0,
        }
    }

    fn seen(at: f64, id: &str, playing: bool, position: f32) -> Seen {
        Seen {
            at,
            track: Some(track(id)),
            playing,
            position,
        }
    }

    /// Play `id` from the top for `secs` seconds, a report every second.
    fn play(listener: &mut Listener, from: f64, id: &str, secs: u32) -> Vec<Event> {
        (0..=secs)
            .flat_map(|i| listener.observe(&seen(from + f64::from(i), id, true, i as f32)))
            .collect()
    }

    fn ended(events: &[Event]) -> Option<(bool, Option<&'static str>)> {
        events.iter().find_map(|event| match event {
            Event::Ended {
                whole, spoilt_by, ..
            } => Some((*whole, *spoilt_by)),
            Event::Started(_) => None,
        })
    }

    #[test]
    fn a_song_heard_from_start_to_end_is_whole() {
        let mut listener = Listener::new(Recording::default());
        let events = play(&mut listener, 0.0, "a", 99);
        assert_eq!(events, [Event::Started(track("a"))]);
        // The next song takes over.
        let events = listener.observe(&seen(100.0, "b", true, 0.1));
        assert_eq!(ended(&events), Some((true, None)));
        assert_eq!(events.last(), Some(&Event::Started(track("b"))));
    }

    #[test]
    fn a_skip_a_pause_or_a_seek_spoils_the_listen() {
        let mut listener = Listener::new(Recording::default());
        play(&mut listener, 0.0, "a", 40);
        let events = listener.observe(&seen(41.0, "b", true, 0.0));
        assert_eq!(
            ended(&events),
            Some((false, Some("skipped before the end")))
        );

        play(&mut listener, 41.0, "b", 10);
        let events = listener.observe(&seen(52.0, "b", false, 10.5));
        assert_eq!(ended(&events), Some((false, Some("paused"))));
        // Carrying on with it afterwards does not start a new listen.
        assert_eq!(listener.observe(&seen(60.0, "b", true, 11.0)), []);

        let mut listener = Listener::new(Recording::default());
        play(&mut listener, 0.0, "a", 10);
        let events = listener.observe(&seen(11.0, "a", true, 50.0));
        assert_eq!(ended(&events), Some((false, Some("seek"))));
    }

    #[test]
    fn a_song_joined_part_way_is_left_until_the_next_one() {
        let mut listener = Listener::new(Recording::default());
        assert_eq!(listener.observe(&seen(0.0, "a", true, 30.0)), []);
        assert_eq!(listener.observe(&seen(1.0, "a", true, 31.0)), []);
        let events = listener.observe(&seen(70.0, "b", true, 0.2));
        assert_eq!(events, [Event::Started(track("b"))]);
    }

    #[test]
    fn a_song_on_repeat_is_a_new_listen_each_time() {
        let mut listener = Listener::new(Recording::default());
        play(&mut listener, 0.0, "a", 99);
        let events = listener.observe(&seen(100.0, "a", true, 0.1));
        assert_eq!(ended(&events), Some((true, None)));
        assert_eq!(events.last(), Some(&Event::Started(track("a"))));
    }

    #[test]
    fn a_position_that_wanders_a_little_is_not_a_seek() {
        let mut listener = Listener::new(Recording::default());
        listener.observe(&seen(0.0, "a", true, 0.0));
        listener.observe(&seen(10.0, "a", true, 10.4));
        listener.observe(&seen(20.0, "a", true, 19.7));
        let events = listener.observe(&seen(99.0, "a", true, 99.0));
        assert_eq!(events, []);
        let events = listener.observe(&seen(100.0, "b", true, 0.0));
        let Some(Event::Ended { strayed, .. }) = events.first() else {
            panic!("the listen should have ended");
        };
        assert!((strayed.0 + 0.3).abs() < 1e-3 && (strayed.1 - 0.4).abs() < 1e-3);
    }
}
