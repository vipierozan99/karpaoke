//! The audio panel: a button to open a file, which becomes a small player
//! once a file is loaded.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use karpaoke_choreography::{Analysis, Choreographer};

use super::decode::decode;
use super::playback::Player;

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
}

impl AudioPanel {
    /// Open `path`, or ask the user for a file if `None`, without blocking.
    /// The current track keeps playing until the new one is ready.
    pub fn open(&mut self, path: Option<PathBuf>) {
        let (tx, rx) = mpsc::channel();
        self.loading = Some(Mutex::new(rx));
        self.loading_name = None;
        self.error = None;

        // Sends fail only if the panel has moved on to another file.
        let spawned = thread::Builder::new()
            .name("audio-open".into())
            .spawn(move || {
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
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let _ = tx.send(Loading::Picked(name));
                let _ = tx.send(Loading::Done(Song::open(path).map(Box::new)));
            });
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
                    self.song = Some(*song);
                    self.scrub = None;
                    self.loading = None;
                }
                Ok(Loading::Done(Err(error))) => {
                    self.error = Some(error);
                    self.loading = None;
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

/// Open the file named on the command line, if there is one.
pub fn open_from_args(mut panel: ResMut<AudioPanel>) {
    if let Some(path) = std::env::args_os().nth(1) {
        panel.open(Some(path.into()));
    }
}

pub fn draw(mut contexts: EguiContexts, mut panel: ResMut<AudioPanel>) -> Result {
    panel.poll_loading();
    let panel = &mut *panel;

    egui::Window::new("Audio")
        .anchor(egui::Align2::RIGHT_TOP, [-24.0, 24.0])
        .resizable(false)
        .show(contexts.ctx_mut()?, |ui| {
            if let Some(song) = &panel.song {
                draw_player(ui, &song.player, &mut panel.scrub);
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

/// Seconds as minutes and seconds, like `3:07`.
fn clock(secs: f32) -> String {
    let secs = secs.max(0.0) as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}
