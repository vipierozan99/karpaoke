//! Turning a song's analysis into movement for one or more fish.
//!
//! The work is split in two. The [`Analysis`] says what happens in the song,
//! part by part. The [`cast`] decides which fish takes which part, and the
//! [`Choreographer`] turns each fish's part into joint positions.

mod analysis;
pub mod cast;
mod choreographer;
mod ensemble;
mod highlights;
mod meter;
mod phrase;
mod rhythm;
mod style;

pub use analysis::{Analysis, Beats, Event, Part};
pub use cast::{CASTABLE, Role};
pub use choreographer::Choreographer;
pub use ensemble::Figure;
pub use meter::Beat;
pub use rhythm::{Hit, HitKind, Rhythm};
pub use style::Style;
