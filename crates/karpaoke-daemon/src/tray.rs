//! The daemon's icon in the system tray: it shows that the daemon is
//! running and what it is doing, and its menu turns recording on and off,
//! opens the simulator and stops the daemon.
//!
//! The icon is a `StatusNotifierItem` on the session bus. KDE and most other
//! desktops show it as is; GNOME needs the `AppIndicator` extension. Without
//! a tray to show it in, the daemon runs as before, and the icon appears
//! as soon as one starts.

use std::io::Cursor;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use ksni::{Category, Icon, ToolTip};
use tracing::{info, warn};

/// The fish, 64 pixels square: the simulator's icon, made smaller.
const ICON_PNG: &[u8] = include_bytes!("../assets/tray.png");

/// What the daemon is doing, as the tray shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The player being followed, or the name being waited for.
    pub player: Following,
    /// The song playing: artist, then title.
    pub song: Option<String>,
    pub doing: Doing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Following {
    Player(String),
    WaitingFor(String),
}

impl Default for Following {
    fn default() -> Self {
        Self::WaitingFor(String::new())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Doing {
    /// Nothing playing.
    #[default]
    Nothing,
    /// A song is playing that cannot be performed, and is not being
    /// recorded.
    Listening,
    Recording,
    /// The fish are performing the song, in step with its sound or by the
    /// player's clock.
    Performing {
        by_sound: bool,
    },
}

struct Tray {
    status: Status,
    /// Whether new songs are recorded. The main loop reads it.
    recording: Arc<AtomicBool>,
    /// Set to stop the daemon.
    stop: Arc<AtomicBool>,
    /// The fish in colour, for a performance, and faded, for the rest.
    lit: Vec<Icon>,
    faded: Vec<Icon>,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "karpaoke-daemon".into()
    }

    fn title(&self) -> String {
        "Karpaoke".into()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        if matches!(self.status.doing, Doing::Performing { .. }) {
            self.lit.clone()
        } else {
            self.faded.clone()
        }
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Karpaoke".into(),
            description: self.lines().join("\n"),
            ..ToolTip::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu: Vec<MenuItem<Self>> = self
            .lines()
            .into_iter()
            .map(|line| {
                StandardItem {
                    label: line,
                    enabled: false,
                    ..StandardItem::default()
                }
                .into()
            })
            .collect();
        menu.push(MenuItem::Separator);
        menu.push(
            CheckmarkItem {
                label: "Record new songs".into(),
                checked: self.recording.load(Ordering::Relaxed),
                activate: Box::new(|tray: &mut Self| {
                    let on = !tray.recording.load(Ordering::Relaxed);
                    tray.recording.store(on, Ordering::Relaxed);
                    info!(
                        "Recording new songs turned {} from the tray.",
                        if on { "on" } else { "off" }
                    );
                }),
                ..CheckmarkItem::default()
            }
            .into(),
        );
        menu.push(
            StandardItem {
                label: "Open the simulator".into(),
                activate: Box::new(|_: &mut Self| open_simulator()),
                ..StandardItem::default()
            }
            .into(),
        );
        menu.push(MenuItem::Separator);
        menu.push(
            StandardItem {
                label: "Stop the daemon".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|tray: &mut Self| {
                    info!("Asked to stop from the tray.");
                    tray.stop.store(true, Ordering::Relaxed);
                }),
                ..StandardItem::default()
            }
            .into(),
        );
        menu
    }
}

impl Tray {
    /// What the daemon is doing, a line at a time.
    fn lines(&self) -> Vec<String> {
        let mut lines = vec![match &self.status.player {
            Following::Player(name) => format!("Following {name}"),
            Following::WaitingFor(name) if name.is_empty() => "Waiting for a player".into(),
            Following::WaitingFor(name) => format!("Waiting for {name}"),
        }];
        if let Some(song) = &self.status.song {
            lines.push(song.clone());
        }
        let doing = match self.status.doing {
            Doing::Nothing => None,
            Doing::Listening => Some("Not analysed yet"),
            Doing::Recording => Some("Recording it, to analyse"),
            Doing::Performing { by_sound: true } => Some("Performing, in step with its sound"),
            Doing::Performing { by_sound: false } => Some("Performing, by the player's clock"),
        };
        lines.extend(doing.map(str::to_owned));
        lines
    }
}

/// The running tray icon.
pub struct TrayIcon {
    handle: Handle<Tray>,
    /// What it shows now.
    shown: Mutex<Status>,
}

impl TrayIcon {
    /// Put the icon in the tray. `recording` is turned on and off from its
    /// menu, and `stop` set to stop the daemon. None if the session bus
    /// will not have it.
    pub fn start(recording: Arc<AtomicBool>, stop: Arc<AtomicBool>) -> Option<Self> {
        let (lit, faded) = match icons() {
            Ok(icons) => icons,
            Err(e) => {
                warn!("No tray icon: could not read its picture: {e}");
                return None;
            }
        };
        let tray = Tray {
            status: Status::default(),
            recording,
            stop,
            lit,
            faded,
        };
        // With no tray on the desktop yet, wait for one rather than give up:
        // it may be about to start, or be turned on later.
        match tray.assume_sni_available(true).spawn() {
            Ok(handle) => Some(Self {
                handle,
                shown: Mutex::default(),
            }),
            Err(e) => {
                warn!("No tray icon: {e}");
                None
            }
        }
    }

    /// Show `status`, if it is not what is shown already.
    pub fn show(&self, status: &Status) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if *shown == *status {
            return;
        }
        shown.clone_from(status);
        let status = status.clone();
        self.handle.update(|tray| tray.status = status);
    }

    /// Take the icon out of the tray.
    pub fn stop(self) {
        self.handle.shutdown().wait();
    }
}

/// The fish in colour, and faded: grey and half see-through.
fn icons() -> Result<(Vec<Icon>, Vec<Icon>), png::DecodingError> {
    let mut decoder = png::Decoder::new(Cursor::new(ICON_PNG));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let mut rgba = vec![0; reader.output_buffer_size().unwrap_or_default()];
    let frame = reader.next_frame(&mut rgba)?;
    if frame.color_type != png::ColorType::Rgba {
        return Err(png::DecodingError::LimitsExceeded);
    }
    rgba.truncate(frame.buffer_size());
    // The tray wants alpha, red, green, blue.
    let argb = |faded: bool| -> Vec<u8> {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[r, g, b, a]| {
                if faded {
                    let grey = ((u16::from(r) * 3 + u16::from(g) * 6 + u16::from(b)) / 10) as u8;
                    [a / 2, grey, grey, grey]
                } else {
                    [a, r, g, b]
                }
            })
            .collect()
    };
    let icon = |data| Icon {
        width: frame.width.cast_signed(),
        height: frame.height.cast_signed(),
        data,
    };
    Ok((vec![icon(argb(false))], vec![icon(argb(true))]))
}

/// Start the simulator from its desktop entry. Under the service manager it
/// gets a unit of its own, so stopping the daemon does not take it too.
fn open_simulator() {
    let mut command = if std::env::var_os("INVOCATION_ID").is_some() {
        let mut command = Command::new("systemd-run");
        command.args(["--user", "--scope", "--collect", "--quiet", "gtk-launch"]);
        command
    } else {
        Command::new("gtk-launch")
    };
    command.arg("karpaoke");
    match command.spawn() {
        Ok(mut child) => {
            // Wait for the launcher in the background, so it is not left a
            // zombie, and say if it failed.
            thread::spawn(move || {
                if child.wait().is_ok_and(|status| !status.success()) {
                    warn!(
                        "Could not open the simulator. Is its desktop entry installed? \
                         crates/karpaoke-sim/desktop/install.sh installs it."
                    );
                }
            });
        }
        Err(e) => warn!("Could not open the simulator: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_reads_in_colour_and_faded() {
        let (lit, faded) = icons().unwrap();
        let (lit, faded) = (&lit[0], &faded[0]);
        assert_eq!((lit.width, lit.height), (64, 64));
        assert_eq!(lit.data.len(), 64 * 64 * 4);
        assert_eq!(faded.data.len(), lit.data.len());
        // Somewhere the fish is opaque and coloured; faded, it is grey.
        let opaque = lit
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .position(|p| p[0] == 255 && p[1] != p[3]);
        let at = opaque.expect("an opaque coloured pixel") * 4;
        assert_eq!(faded.data[at], 127);
        assert!(
            faded.data[at + 1] == faded.data[at + 2] && faded.data[at + 2] == faded.data[at + 3]
        );
    }

    #[test]
    fn the_menu_says_what_the_daemon_is_doing() {
        let mut tray = Tray {
            status: Status::default(),
            recording: Arc::new(AtomicBool::new(true)),
            stop: Arc::new(AtomicBool::new(false)),
            lit: Vec::new(),
            faded: Vec::new(),
        };
        assert_eq!(tray.lines(), ["Waiting for a player"]);
        tray.status = Status {
            player: Following::Player("spotify".into()),
            song: Some("Alfie Templeman - Things I Thought Were Mine".into()),
            doing: Doing::Performing { by_sound: true },
        };
        assert_eq!(
            tray.lines(),
            [
                "Following spotify",
                "Alfie Templeman - Things I Thought Were Mine",
                "Performing, in step with its sound"
            ]
        );
    }
}
