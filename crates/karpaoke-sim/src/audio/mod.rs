//! Playing a local audio file: decoding it, sending it to the speakers, and
//! the panel that controls it. Or following the song in the media player
//! instead, through karpaoke-daemon.

mod decode;
pub mod follow;
pub mod panel;
mod playback;
