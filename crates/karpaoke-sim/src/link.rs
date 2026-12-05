//! The simulator as a client of karpaoke-daemon: the daemon puts on the
//! show for the song in the media player and sends every fish's targets;
//! the simulator shows the fish following them through its model of the
//! motors, as real servos would.
//!
//! The song's analysis is opened here too, with a choreographer kept in
//! step with the daemon's cast and style, but only to draw the timeline and
//! the cast. Changes made in the panels are sent to the daemon, which owns
//! them.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bevy::prelude::*;
use karpaoke_core::Joint;
use karpaoke_link::{Command, Message, Schedule, Show, line, monotonic_secs, socket_path};

use crate::audio::panel::AudioPanel;
use crate::rig::Rig;

/// How often to try the daemon again when it is not there.
const RETRY: Duration = Duration::from_secs(1);
/// For this long after a change here, the daemon's word on it is old news,
/// so a slider being dragged does not jump back.
const OWN_CHANGE_HOLDS: Duration = Duration::from_millis(500);

/// A connection to the daemon.
struct Connection {
    writer: UnixStream,
    /// Only the exchange system reads it.
    messages: Mutex<Receiver<Message>>,
}

#[derive(Resource, Default)]
pub struct Link {
    connection: Option<Connection>,
    last_try: Option<Instant>,
    /// The fish's targets from the daemon.
    pub schedule: Schedule,
    /// The show as the daemon last told it.
    daemon_show: Option<Show>,
    /// The show with the changes made here lately, and when they were made.
    /// It stands until the daemon has had time to answer.
    own_show: Option<(Show, Instant)>,
    /// The fish count last given to the rig.
    fish_count: Option<usize>,
    /// The rig last sent.
    rig: Option<karpaoke_link::Rig>,
}

impl Link {
    pub fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    /// The show as it stands: the changes made here lately, else what the
    /// daemon last said.
    pub fn show(&self) -> Option<&Show> {
        match &self.own_show {
            Some((show, at)) if at.elapsed() < OWN_CHANGE_HOLDS => Some(show),
            _ => self.daemon_show.as_ref(),
        }
    }

    /// Whether the fish should move to the daemon's targets now.
    pub fn drives(&self) -> bool {
        self.is_connected() && self.schedule.poses_at(monotonic_secs()).is_some()
    }

    fn send(&mut self, command: &Command) {
        let Some(connection) = &mut self.connection else {
            return;
        };
        if connection
            .writer
            .write_all(line(command).as_bytes())
            .is_err()
        {
            self.drop_connection();
        }
    }

    fn drop_connection(&mut self) {
        self.connection = None;
        self.schedule.clear();
        self.daemon_show = None;
        self.own_show = None;
        self.fish_count = None;
        self.rig = None;
    }
}

/// Connect to the daemon when following is on, take in what it sends, and
/// keep the song, the fish and the player's clock in step with it.
pub fn exchange(mut link: ResMut<Link>, mut audio: ResMut<AudioPanel>, mut rig: ResMut<Rig>) {
    if !audio.follow {
        if link.is_connected() {
            link.drop_connection();
        }
        return;
    }
    if !link.is_connected() && link.last_try.is_none_or(|at| at.elapsed() >= RETRY) {
        link.last_try = Some(Instant::now());
        link.connection = connect();
    }

    // Take in everything that came since last frame.
    let mut gone = false;
    let mut incoming = Vec::new();
    if let Some(connection) = &link.connection {
        let messages = connection.messages.lock().expect("only read here");
        loop {
            match messages.try_recv() {
                Ok(message) => incoming.push(message),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
    }
    for message in incoming {
        match message {
            Message::Frames(frames) => link.schedule.take(frames),
            Message::Show(show) => {
                if show.from_other_code()
                    && link
                        .daemon_show
                        .as_ref()
                        .is_none_or(|old| old.code != show.code)
                {
                    warn!(
                        "karpaoke-daemon was built from other shared code ({}) than the \
                         simulator ({}).",
                        if show.code.is_empty() {
                            "older"
                        } else {
                            &show.code
                        },
                        karpaoke_link::CODE
                    );
                }
                link.daemon_show = Some(show);
            }
        }
    }
    if gone {
        link.drop_connection();
    }

    let Some(show) = link.show().cloned() else {
        return;
    };
    // Only when the show's count changes, so a change made here is not
    // undone before it is sent.
    if link.fish_count != Some(show.fish_count) {
        rig.fish_count = show.fish_count;
        link.fish_count = Some(show.fish_count);
    }
    // Open the daemon's song, once.
    if let Some(song) = &show.song
        && audio.followed() != Some(song.directory.as_path())
    {
        audio.open_followed(song.directory.clone());
    }
    let Some(song) = audio
        .song
        .as_mut()
        .filter(|song| song.followed.as_ref() == show.song.as_ref().map(|song| &song.directory))
    else {
        return;
    };
    if let Some((position, playing)) = link.schedule.position_at(monotonic_secs()) {
        song.player.follow(position, SystemTime::now(), playing);
    }
    if let Some(choreographer) = &mut song.choreographer {
        choreographer.style = show.style;
        if choreographer.limits != show.limits {
            choreographer.limits.clone_from(&show.limits);
        }
        if choreographer.cast() != show.cast.as_slice() && !show.cast.is_empty() {
            choreographer.set_cast(show.cast.clone());
        }
    }
}

/// Send the daemon what was changed here this frame: the fish count, the
/// style and the cast from the panels, and what the motors are like.
pub fn send_changes(mut link: ResMut<Link>, audio: Res<AudioPanel>, rig: Res<Rig>) {
    if !link.is_connected() {
        return;
    }
    let motors = karpaoke_link::Rig {
        delay: Joint::ALL.map(|joint| rig.delay(joint) + rig.sync_offset),
        limits: Some(rig.limits()),
    };
    if link.rig.as_ref() != Some(&motors) {
        link.send(&Command::Rig(motors.clone()));
        link.rig = Some(motors);
    }

    let Some(mut show) = link.show().cloned() else {
        return;
    };
    let mut commands = Vec::new();
    if rig.fish_count != show.fish_count {
        show.fish_count = rig.fish_count;
        commands.push(Command::FishCount(rig.fish_count));
    }
    // Only the daemon's own song: the one open here may be the last one,
    // while the daemon has none on stage, and a cast sent for it would be
    // turned down, and sent again, for ever.
    let mirror = audio
        .song
        .as_ref()
        .filter(|song| {
            song.followed.is_some()
                && song.followed.as_ref() == show.song.as_ref().map(|song| &song.directory)
        })
        .and_then(|song| song.choreographer.as_ref());
    if let Some(choreographer) = mirror {
        if choreographer.style != show.style {
            show.style = choreographer.style;
            commands.push(Command::Style(choreographer.style));
        }
        let cast = choreographer.cast();
        if cast != show.cast.as_slice() && cast.len() == show.fish_count {
            show.cast = cast.to_vec();
            commands.push(Command::Cast(show.cast.clone()));
        }
    }
    if commands.is_empty() {
        return;
    }
    for command in &commands {
        link.send(command);
    }
    link.fish_count = Some(show.fish_count);
    link.own_show = Some((show, Instant::now()));
}

fn connect() -> Option<Connection> {
    let stream = UnixStream::connect(socket_path()).ok()?;
    let reader = stream.try_clone().ok()?;
    let (send, messages) = mpsc::channel();
    thread::Builder::new()
        .name("daemon-link".into())
        .spawn(move || {
            for text in BufReader::new(reader).lines() {
                let Ok(text) = text else { return };
                match serde_json::from_str::<Message>(&text) {
                    Ok(message) => {
                        if send.send(message).is_err() {
                            return;
                        }
                    }
                    Err(e) => warn!("Could not read the daemon: {e}"),
                }
            }
        })
        .ok()?;
    info!("Connected to karpaoke-daemon.");
    Some(Connection {
        writer: stream,
        messages: Mutex::new(messages),
    })
}
