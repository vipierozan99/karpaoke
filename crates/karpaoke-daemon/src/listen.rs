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
    /// How far out `at` may be either way, in seconds: half the time the
    /// player took to answer, which is long on a busy machine.
    pub slack: f32,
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
        /// How far into the song it had got, in seconds.
        position: f32,
        /// The furthest the reported position ran ahead of and behind the
        /// clock, in seconds.
        strayed: (f32, f32),
    },
}

/// The listen being followed.
struct Listen {
    track: Track,
    /// The first report of it.
    first: Mark,
    /// The latest report of it.
    last: Mark,
    /// Since when the position has been out of step with the clock.
    astray_since: Option<f64>,
    /// The least and most the reported position has differed from where
    /// the clock says it should be.
    strayed: (f32, f32),
}

/// One report of the position.
#[derive(Clone, Copy)]
struct Mark {
    at: f64,
    position: f32,
    slack: f32,
}

impl Mark {
    fn of(seen: &Seen) -> Self {
        Self {
            at: seen.at,
            position: seen.position,
            slack: seen.slack,
        }
    }

    /// How far `seen` is from where the clock says the position should
    /// have got to since this report, and how much of that the two
    /// reports' timing could account for.
    fn off(self, seen: &Seen) -> (f32, f32) {
        let off = seen.position - self.position - (seen.at - self.at) as f32;
        (off, self.slack + seen.slack)
    }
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
            let near_end = |position: f32| position >= listen.track.length - edge;
            let reached_end = near_end(listen.last.position);
            let same = id == Some(listen.track.id.as_str());
            // The same song from the top again counts as a new listen.
            let again = same && reached_end && seen.position < edge;
            let spoilt_by = if !same || again {
                (!reached_end).then_some("skipped before the end")
            } else if !seen.playing {
                Some("paused")
            } else {
                // A jump away from where the clock says the song should be
                // is a seek. Staying away without a jump means the sound
                // stopped for a while, which leaves a hole in the recording,
                // but only if it lasts: a busy machine makes the player
                // report an old position for a moment and then catch up.
                // At the very end it only means the player is slow to hand
                // over to the next song.
                let (step, step_slack) = listen.last.off(seen);
                let (off, off_slack) = listen.first.off(seen);
                listen.strayed = (listen.strayed.0.min(off), listen.strayed.1.max(off));
                listen.last = Mark::of(seen);
                let limit = self.settings.seek_secs;
                let astray = off.abs() > limit + off_slack;
                if !astray || near_end(seen.position) {
                    listen.astray_since = None;
                    None
                } else if step.abs() > limit + step_slack {
                    Some("seek")
                } else {
                    let since = *listen.astray_since.get_or_insert(seen.at);
                    let lasted = (seen.at - since) as f32 >= self.settings.stall_secs;
                    lasted.then_some(if off < 0.0 {
                        "playback stalled"
                    } else {
                        "the position ran ahead of the clock"
                    })
                }
            };
            if !same || again || spoilt_by.is_some() {
                let listen = self.listen.take().expect("checked above");
                // A song spoilt part way is left alone until it comes round
                // again.
                self.ignoring = (same && !again).then(|| listen.track.id.clone());
                events.push(Event::Ended {
                    whole: spoilt_by.is_none(),
                    spoilt_by,
                    position: listen.last.position,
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
                    first: Mark::of(seen),
                    last: Mark::of(seen),
                    astray_since: None,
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
            slack: 0.0,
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
    fn falling_behind_spoils_a_listen_in_the_middle_but_not_at_the_end() {
        // The position stops half way and stays behind: the sound stopped.
        let mut listener = Listener::new(Recording::default());
        play(&mut listener, 0.0, "a", 50);
        let stuck: Vec<Event> = (51..=56)
            .flat_map(|at| listener.observe(&seen(f64::from(at), "a", true, 50.0)))
            .collect();
        assert_eq!(ended(&stuck), Some((false, Some("playback stalled"))));

        // It stops for two seconds at the very end, before the next song
        // takes over: nothing was lost.
        let mut listener = Listener::new(Recording::default());
        play(&mut listener, 0.0, "a", 99);
        assert_eq!(listener.observe(&seen(100.0, "a", true, 99.5)), []);
        assert_eq!(listener.observe(&seen(101.5, "a", true, 99.5)), []);
        let events = listener.observe(&seen(102.0, "b", true, 0.1));
        assert_eq!(ended(&events), Some((true, None)));
    }

    #[test]
    fn a_busy_machine_does_not_spoil_a_listen() {
        let mut listener = Listener::new(Recording::default());
        play(&mut listener, 0.0, "a", 50);
        // An answer that took four seconds to come says little about when
        // its position was true.
        let late = Seen {
            slack: 2.0,
            ..seen(53.0, "a", true, 51.2)
        };
        assert_eq!(listener.observe(&late), []);
        // The player reports an old position for two seconds, then catches
        // up in one jump.
        for at in [54.0, 55.0, 56.0] {
            assert_eq!(listener.observe(&seen(at, "a", true, 54.0)), []);
        }
        assert_eq!(listener.observe(&seen(57.0, "a", true, 57.0)), []);
        let rest: Vec<Event> = (58..=99)
            .flat_map(|i| listener.observe(&seen(f64::from(i), "a", true, i as f32)))
            .collect();
        assert_eq!(rest, []);
        let events = listener.observe(&seen(100.0, "b", true, 0.1));
        assert_eq!(ended(&events), Some((true, None)));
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
