//! The audio panel: a button to open a file, which becomes a small player
//! once a file is loaded.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use karpaoke_choreography::{Analysis, Choreographer};

use super::decode::decode;
use super::playback::Player;
use crate::link::Link;

/// File extensions offered in the file dialog. Other files can still be
/// picked; the decoder goes by content.
const EXTENSIONS: &[&str] = &["flac", "mp3", "m4a", "ogg", "wav", "mka", "webm"];

/// Progress reports from the thread that opens a file.
enum Loading {
    /// The user picked this file and it is being decoded.
    Picked(String),
    /// The user closed the file dialog without picking anything.
    Cancelled,
    /// Boxed because a song is far larger than the other reports.
    Done(Result<Box<Song>, String>),
}

/// An open audio file and what is known about it.
pub struct Song {
    pub player: Player,
    /// Present when the worker has analysed this file.
    pub choreographer: Option<Choreographer>,
    /// Why the analysis could not be used, if it exists but is unusable.
    analysis_error: Option<String>,
    path: PathBuf,
    /// The song directory from karpaoke-daemon it was opened from, when it
    /// follows the media player rather than playing here.
    pub followed: Option<PathBuf>,
}

impl Song {
    fn open(path: PathBuf) -> Result<Self, String> {
        let player = Player::new(decode(&path)?)?;
        let (choreographer, analysis_error) = match Analysis::load_for(&path) {
            // One fish to start with; the rig recasts for however many there are.
            Ok(analysis) => (analysis.map(|a| Choreographer::new(a, 1)), None),
            Err(error) => (None, Some(error)),
        };
        Ok(Self {
            player,
            choreographer,
            analysis_error,
            path,
            followed: None,
        })
    }

    /// Open a song the daemon has recorded and analysed, to follow it as it
    /// plays in the media player.
    fn open_followed(directory: PathBuf) -> Result<Self, String> {
        let path = directory.join("recording.wav");
        let player = Player::following(decode(&path)?);
        let analysis = directory.join("analysis.json");
        let (choreographer, analysis_error) = match fs::read_to_string(&analysis)
            .map_err(|e| e.to_string())
            .and_then(|json| Analysis::from_json(&json))
        {
            Ok(analysis) => (Some(Choreographer::new(analysis, 1)), None),
            Err(error) => (None, Some(format!("{}: {error}", analysis.display()))),
        };
        Ok(Self {
            player,
            choreographer,
            analysis_error,
            path,
            followed: Some(directory),
        })
    }
}

#[derive(Resource, Default)]
pub struct AudioPanel {
    pub song: Option<Song>,
    /// Reports from a file being opened, if one is.
    loading: Option<Mutex<Receiver<Loading>>>,
    /// Name of the file being decoded, once the user has picked it.
    loading_name: Option<String>,
    error: Option<String>,
    /// Where the playbar is being dragged to, in seconds. The player only
    /// seeks when the drag ends, so audio keeps playing during the drag.
    scrub: Option<f32>,
    /// Follow the media player through karpaoke-daemon.
    pub follow: bool,
    /// The song directory being opened to follow, if one is.
    following_to: Option<PathBuf>,
}

impl AudioPanel {
    /// Open `path`, or ask the user for a file if `None`, without blocking.
    /// The current track keeps playing until the new one is ready. Once it
    /// is, following the media player stops, or it would put its own song
    /// back.
    pub fn open(&mut self, path: Option<PathBuf>) {
        self.following_to = None;
        self.load(move |tx| {
            let picked = path.or_else(|| {
                rfd::FileDialog::new()
                    .set_title("Open audio file")
                    .add_filter("Audio", EXTENSIONS)
                    .add_filter("All files", &["*"])
                    .pick_file()
            });
            let Some(path) = picked else {
                let _ = tx.send(Loading::Cancelled);
                return;
            };
            let name = path
                .file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned());
            let _ = tx.send(Loading::Picked(name));
            let _ = tx.send(Loading::Done(Song::open(path).map(Box::new)));
        });
    }

    /// Open the daemon's song in `directory` to follow it, without blocking.
    pub fn open_followed(&mut self, directory: PathBuf) {
        self.following_to = Some(directory.clone());
        self.load(move |tx| {
            let _ = tx.send(Loading::Picked("the song playing".into()));
            let song = Song::open_followed(directory).map(Box::new);
            let _ = tx.send(Loading::Done(song));
        });
    }

    /// The song directory being followed or being opened to follow.
    pub fn followed(&self) -> Option<&Path> {
        self.following_to
            .as_deref()
            .or_else(|| self.song.as_ref().and_then(|song| song.followed.as_deref()))
    }

    /// Run `job` on a thread of its own, taking in what it reports.
    fn load(&mut self, job: impl FnOnce(&mpsc::Sender<Loading>) + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.loading = Some(Mutex::new(rx));
        self.loading_name = None;
        self.error = None;

        // Sends fail only if the panel has moved on to another file.
        let spawned = thread::Builder::new()
            .name("audio-open".into())
            .spawn(move || job(&tx));
        if let Err(error) = spawned {
            self.loading = None;
            self.error = Some(format!("Could not start loading: {error}"));
        }
    }

    /// Take in whatever the opening thread has reported since last frame.
    fn poll_loading(&mut self) {
        loop {
            let Some(loading) = &self.loading else { return };
            // Only this method locks it, so it cannot be poisoned or held.
            let report = loading.lock().unwrap().try_recv();
            match report {
                Ok(Loading::Picked(name)) => self.loading_name = Some(name),
                Ok(Loading::Done(Ok(song))) => {
                    if song.followed.is_none() {
                        self.follow = false;
                    }
                    self.song = Some(*song);
                    self.scrub = None;
                    self.loading = None;
                    self.following_to = None;
                }
                Ok(Loading::Done(Err(error))) => {
                    self.error = Some(error);
                    self.loading = None;
                    // Not cleared: a song that cannot be opened is not
                    // tried again and again.
                }
                Ok(Loading::Cancelled) => self.loading = None,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("Loading stopped unexpectedly.".into());
                    self.loading = None;
                }
            }
        }
    }
}

/// Open the file named on the command line, if there is one; else follow
/// the media player, as the simulator does from the start.
pub fn open_from_args(mut panel: ResMut<AudioPanel>) {
    match std::env::args_os().nth(1) {
        Some(flag) if flag == "--follow" => panel.follow = true,
        Some(path) => panel.open(Some(path.into())),
        None => panel.follow = true,
    }
}

pub fn draw(mut contexts: EguiContexts, mut panel: ResMut<AudioPanel>, link: Res<Link>) -> Result {
    panel.poll_loading();
    let panel = &mut *panel;

    egui::Window::new("Audio")
        .anchor(egui::Align2::RIGHT_TOP, [-24.0, 24.0])
        .resizable(false)
        .show(contexts.ctx_mut()?, |ui| {
            ui.checkbox(&mut panel.follow, "Follow the media player")
                .on_hover_text(
                    "Let karpaoke-daemon run the show for the song playing in the media \
                     player, once it has recorded and analysed it.",
                );
            if panel.follow {
                ui.weak(link_status(&link));
                if let Some(warning) = other_code(&link) {
                    ui.colored_label(ui.visuals().warn_fg_color, warning);
                }
            }
            if let Some(song) = &panel.song {
                ui.add_enabled_ui(!song.player.is_following(), |ui| {
                    draw_player(ui, &song.player, &mut panel.scrub);
                });
                draw_analysis(ui, song);
            }

            if panel.loading.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match &panel.loading_name {
                        Some(name) => format!("Loading {name}…"),
                        None => "Choosing a file…".into(),
                    });
                });
            } else {
                let label = if panel.song.is_some() {
                    "Open another file…"
                } else {
                    "Open audio file…"
                };
                if ui.button(label).clicked() {
                    panel.open(None);
                }
            }

            if let Some(error) = &panel.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
    Ok(())
}

fn draw_player(ui: &mut egui::Ui, player: &Player, scrub: &mut Option<f32>) {
    let duration = player.track().duration_secs();
    ui.label(&player.track().name);

    ui.horizontal(|ui| {
        let playing = player.is_playing();
        let button = egui::Button::new(if playing { "⏸" } else { "▶" });
        if ui.add_sized([32.0, 20.0], button).clicked() {
            player.set_playing(!playing);
        }

        let mut secs = scrub.unwrap_or_else(|| player.position_secs());
        ui.spacing_mut().slider_width = 320.0;
        let bar = ui.add(egui::Slider::new(&mut secs, 0.0..=duration).show_value(false));
        if bar.dragged() {
            *scrub = Some(secs);
        } else if bar.drag_stopped() || bar.changed() {
            player.seek_secs(scrub.take().unwrap_or(secs));
        }

        ui.monospace(format!("{} / {}", clock(secs), clock(duration)));
    });
}

fn draw_analysis(ui: &mut egui::Ui, song: &Song) {
    if let Some(choreographer) = &song.choreographer {
        let analysis = choreographer.analysis();
        let parts: Vec<&str> = analysis.present_parts().map(|(name, _)| name).collect();
        ui.label(format!(
            "Analysis loaded: {} beats, {} parts ({}).",
            analysis.beats.times.len(),
            parts.len(),
            parts.join(", ")
        ));
        return;
    }

    match &song.analysis_error {
        Some(error) => ui.colored_label(ui.visuals().error_fg_color, error),
        None => ui.label("No analysis for this file, so the fish cannot follow it."),
    };
    ui.label("To make one, run this from the project folder, then open the file again:");
    let command = format!(
        "uv run --project worker karpaoke-analyse '{}'",
        song.path.display()
    );
    ui.add(egui::Label::new(egui::RichText::new(command).monospace()).selectable(true));
}

/// How the connection to the daemon is, in a few words.
fn link_status(link: &Link) -> String {
    let Some(show) = link.show().filter(|_| link.is_connected()) else {
        return "Waiting for karpaoke-daemon…".into();
    };
    match &show.song {
        None => "Connected. No analysed song is playing.".into(),
        Some(song) => {
            let by = if link.schedule.by_sound() {
                "by its sound"
            } else {
                "by the player"
            };
            format!("{} - {}, followed {by}.", song.artist, song.title)
        }
    }
}

/// A warning if the daemon was built from other shared code than the
/// simulator, so that what it sends the fish may not match what the
/// timeline shows.
fn other_code(link: &Link) -> Option<String> {
    let show = link
        .show()
        .filter(|show| link.is_connected() && show.from_other_code())?;
    let theirs = if show.code.is_empty() {
        "older code".to_owned()
    } else {
        format!("code {}", show.code)
    };
    Some(format!(
        "The daemon was built from {theirs}, the simulator from code {}: the fish may not \
         move as the timeline shows. Rebuild the one that is behind; an installed daemon \
         with crates/karpaoke-daemon/systemd/install.sh.",
        karpaoke_link::CODE
    ))
}

/// Seconds as minutes and seconds, like `3:07`.
fn clock(secs: f32) -> String {
    let secs = secs.max(0.0) as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}
