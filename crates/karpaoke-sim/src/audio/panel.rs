//! The audio panel: a button to open a file, which becomes a small player
//! once a file is loaded.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};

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
    Done(Result<Player, String>),
}

#[derive(Resource, Default)]
pub struct AudioPanel {
    player: Option<Player>,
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
                let _ = tx.send(Loading::Done(decode(&path).and_then(Player::new)));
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
                Ok(Loading::Done(Ok(player))) => {
                    self.player = Some(player);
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
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -24.0])
        .resizable(false)
        .show(contexts.ctx_mut()?, |ui| {
            if let Some(player) = &panel.player {
                draw_player(ui, player, &mut panel.scrub);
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
                let label = if panel.player.is_some() {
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

/// Seconds as minutes and seconds, like `3:07`.
fn clock(secs: f32) -> String {
    let secs = secs.max(0.0) as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}
