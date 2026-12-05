//! Recording what a player sends to the speakers, with `pw-record`.
//!
//! The recorder taps the player's own stream in PipeWire, not the speakers,
//! so other programs' sounds stay out of the recording and nothing is put
//! in the way of the audio.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

/// The format the worker decodes songs to, so nothing is lost on the way.
const RATE: &str = "44100";
const CHANNELS: &str = "2";
/// What PipeWire calls a program's playback stream.
const PLAYBACK_STREAM: &str = "Stream/Output/Audio";
/// The properties of a stream that can name the program it belongs to.
const NAME_PROPERTIES: [&str; 3] = [
    "application.name",
    "application.process.binary",
    "node.name",
];

/// A recording in progress.
pub struct Recorder {
    child: Child,
    pub path: PathBuf,
}

impl Recorder {
    /// Start recording the playback stream of the program whose name
    /// contains `player`, into a WAV file at `path`.
    ///
    /// # Errors
    ///
    /// If the program has no playback stream at the moment, or `pw-record`
    /// cannot be run. The error is a message fit to show the user.
    pub fn start(player: &str, path: &Path) -> Result<Self, String> {
        let stream = playback_stream(player)?
            .ok_or_else(|| format!("{player} has no playback stream in PipeWire"))?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)
                .map_err(|e| format!("Could not create {}: {e}", directory.display()))?;
        }
        let child = Command::new("pw-record")
            .args(["--target", &stream.to_string()])
            .args(["--rate", RATE, "--channels", CHANNELS, "--format", "s16"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not run pw-record: {e}"))?;
        Ok(Self {
            child,
            path: path.to_owned(),
        })
    }

    /// Stop recording and wait for the file to be finished.
    pub fn stop(mut self) -> io::Result<()> {
        // Asked to stop, pw-record writes the length into the file's header
        // before it exits. Killed outright, it leaves a file with none.
        if let Some(pid) = i32::try_from(self.child.id()).ok().and_then(Pid::from_raw) {
            // It may have exited already, which is fine.
            let _ = kill_process(pid, Signal::INT);
        }
        self.child.wait().map(|_| ())
    }
}

/// The serial number of the playback stream that belongs to the program
/// whose name contains `player`, if it has one.
fn playback_stream(player: &str) -> Result<Option<u64>, String> {
    let output = Command::new("pw-dump")
        .output()
        .map_err(|e| format!("Could not run pw-dump: {e}"))?;
    let objects: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Could not read what pw-dump wrote: {e}"))?;
    Ok(find_stream(&objects, player))
}

fn find_stream(objects: &Value, player: &str) -> Option<u64> {
    let player = player.to_lowercase();
    objects.as_array()?.iter().find_map(|object| {
        let properties = &object["info"]["props"];
        let is_playback = properties["media.class"] == PLAYBACK_STREAM;
        let named = NAME_PROPERTIES.iter().any(|key| {
            properties[key]
                .as_str()
                .is_some_and(|name| name.to_lowercase().contains(&player))
        });
        (is_playback && named)
            .then(|| properties["object.serial"].as_u64())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_players_own_stream_among_everything_in_pipewire() {
        let objects: Value = serde_json::from_str(
            r#"[
            {"id": 54, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Audio/Sink", "node.name": "speakers", "object.serial": 60}}},
            {"id": 70, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Output/Audio", "application.name": "Firefox",
                "object.serial": 801}}},
            {"id": 71, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Input/Audio", "application.name": "spotify",
                "object.serial": 802}}},
            {"id": 72, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Output/Audio", "application.name": "spotify",
                "application.process.binary": "spotify", "object.serial": 803}}},
            {"id": 9, "type": "PipeWire:Interface:Client", "info": {"props": {}}}
        ]"#,
        )
        .unwrap();
        assert_eq!(find_stream(&objects, "Spotify"), Some(803));
        assert_eq!(find_stream(&objects, "vlc"), None);
    }
}
