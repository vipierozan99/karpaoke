//! Asking a media player what it is playing, over MPRIS: the interface
//! desktop players offer on the session bus.

use std::collections::HashMap;
use std::time::Instant;

use zbus::fdo::DBusProxy;
use zbus::proxy::CacheProperties;
use zbus::{Connection, OwnedVariant, Proxy, block_on};

use crate::listen::Track;

/// Every MPRIS player's bus name starts with this.
const NAME_PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const INTERFACE: &str = "org.mpris.MediaPlayer2.Player";
/// MPRIS gives times in millionths of a second.
const MICROS: f32 = 1_000_000.0;

/// A media player on the session bus.
pub struct Player {
    /// Its name on the bus, less the prefix every player has.
    pub name: String,
    proxy: Proxy<'static>,
}

/// What a player says it is doing.
pub struct Report {
    pub track: Option<Track>,
    pub playing: bool,
    /// Seconds into the song.
    pub position: f32,
    /// When the position was asked for and when the answer came. The
    /// position is from some moment in between.
    pub asked: Instant,
    pub answered: Instant,
}

impl Player {
    /// The first player whose name contains `wanted`, in any case. None if
    /// no such player is running.
    pub fn find(connection: &Connection, wanted: &str) -> zbus::Result<Option<Self>> {
        let wanted = wanted.to_lowercase();
        let names = block_on(async { DBusProxy::new(connection).await?.list_names().await })?;
        let Some(name) = names
            .iter()
            .filter_map(|name| name.as_str().strip_prefix(NAME_PREFIX))
            .find(|name| name.to_lowercase().contains(&wanted))
        else {
            return Ok(None);
        };
        let builder = zbus::proxy::Builder::new(connection)
            .destination(format!("{NAME_PREFIX}{name}"))
            .path(PATH)
            .interface(INTERFACE)
            // The position changes all the time without the player saying
            // so, so every question has to go to the player.
            .cache_properties(CacheProperties::No);
        Ok(Some(Self {
            name: name.to_owned(),
            proxy: block_on(builder.build())?,
        }))
    }

    /// Ask the player what it is doing. An error means it has gone away.
    pub fn report(&self) -> zbus::Result<Report> {
        block_on(async {
            let status: String = self.proxy.get_property("PlaybackStatus").await?;
            let metadata: HashMap<String, OwnedVariant> =
                self.proxy.get_property("Metadata").await?;
            let asked = Instant::now();
            let position: i64 = self.proxy.get_property("Position").await?;
            let answered = Instant::now();
            Ok(Report {
                track: track(&metadata),
                playing: status == "Playing",
                position: position as f32 / MICROS,
                asked,
                answered,
            })
        })
    }
}

/// The song the metadata describes, if it describes one.
fn track(metadata: &HashMap<String, OwnedVariant>) -> Option<Track> {
    let text = |key: &str| -> Option<String> {
        let value = metadata.get(key)?;
        // The track's name is an object path by the standard and plain
        // text from some players.
        <&str>::try_from(value)
            .map(str::to_owned)
            .or_else(|_| {
                zbus::OwnedObjectPath::try_from(value.clone()).map(|path| path.to_string())
            })
            .ok()
    };
    let id = text("mpris:trackid").filter(|id| !id.is_empty())?;
    let length = metadata.get("mpris:length").and_then(|value| {
        u64::try_from(value)
            .map(|micros| micros as f32)
            .or_else(|_| i64::try_from(value).map(|micros| micros as f32))
            .ok()
    })?;
    let artist = metadata
        .get("xesam:artist")
        .and_then(|value| Vec::<String>::try_from(value.clone()).ok())
        .map_or_else(String::new, |artists| artists.join(", "));
    Some(Track {
        id,
        title: text("xesam:title").unwrap_or_default(),
        artist,
        length: length / MICROS,
    })
}
