//! The daemon's settings, read from a TOML file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Everything in the settings file. A setting the file leaves out keeps its
/// default.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The media player to follow: any part of its name, in any case. Empty
    /// follows whichever player is found first.
    pub player: String,
    /// How often the player is asked what it is playing, in seconds.
    pub poll_secs: f32,
    /// How much the daemon says: `error`, `warn`, `info`, `debug` or
    /// `trace`. The `RUST_LOG` environment variable overrides it.
    pub log_level: String,
    /// Show an icon in the system tray, with a menu to control the daemon.
    pub tray: bool,
    pub recording: Recording,
    pub analysis: Analysis,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    /// Record each song the first time it is heard.
    pub enabled: bool,
    /// A listen is whole when it started within this many seconds of the
    /// start of the song and reached within this many seconds of its end.
    pub edge_secs: f32,
    /// How far the position the player reports can stray from the clock, in
    /// seconds, before it counts as a seek or as the sound having stopped.
    pub seek_secs: f32,
    /// How long the position has to stay behind the clock, in seconds,
    /// before the sound is taken to have stopped for a while. A busy
    /// machine makes the player report late without losing any sound.
    pub stall_secs: f32,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Analysis {
    /// Analyse each recording once it is kept, and at the start any kept
    /// before that have no analysis yet.
    pub enabled: bool,
    /// The worker's project directory. Empty means the worker in the
    /// checkout the daemon was built from.
    pub worker: String,
    /// How many cores the worker may use; 0 means all of them.
    pub threads: usize,
}

impl Default for Analysis {
    fn default() -> Self {
        Self {
            enabled: true,
            worker: String::new(),
            threads: 2,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            player: "spotify".into(),
            poll_secs: 0.1,
            log_level: "info".into(),
            tray: true,
            recording: Recording::default(),
            analysis: Analysis::default(),
        }
    }
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            enabled: true,
            edge_secs: 3.0,
            seek_secs: 1.5,
            stall_secs: 3.0,
        }
    }
}

impl Config {
    /// Read the settings from `path`, or from the usual place when no path
    /// is given. A file in the usual place that does not exist means the
    /// defaults; a file that was asked for by name has to be there.
    ///
    /// # Errors
    ///
    /// If the file cannot be read or is not valid. The error is a message
    /// fit to show the user.
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        let (path, required) = match path {
            Some(path) => (path.to_owned(), true),
            None => match Self::usual_path() {
                Some(path) => (path, false),
                None => return Ok(Self::default()),
            },
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound && !required => {
                return Ok(Self::default());
            }
            Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
        };
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Where the settings file is looked for: `karpaoke/daemon.toml` in the
    /// user's configuration directory.
    pub fn usual_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("karpaoke").join("daemon.toml"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_shows_the_defaults() {
        let example: Config = toml::from_str(include_str!("../daemon.example.toml")).unwrap();
        assert_eq!(example, Config::default());
    }

    #[test]
    fn a_setting_left_out_keeps_its_default() {
        let config: Config =
            toml::from_str("player = \"vlc\"\n[recording]\nenabled = false").unwrap();
        assert_eq!(config.player, "vlc");
        assert!(!config.recording.enabled);
        assert_eq!(config.recording.edge_secs, 3.0);
    }

    #[test]
    fn a_misspelt_setting_is_an_error() {
        assert!(toml::from_str::<Config>("playr = \"vlc\"").is_err());
    }
}
