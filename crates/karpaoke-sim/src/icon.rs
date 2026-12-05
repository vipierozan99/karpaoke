//! The window icon. Bevy has no setting for it, so it is handed to the winit
//! window directly. `assets/icon.png` is rendered from `karpaoke-icon.svg` at
//! the repository root:
//!
//! ```sh
//! magick -background none -density 192 karpaoke-icon.svg -resize 256x256 \
//!     -depth 8 PNG32:crates/karpaoke-sim/assets/icon.png
//! ```
//!
//! On Wayland the compositor takes the icon from a desktop file instead, so
//! this has no effect there.

use bevy::ecs::system::NonSendMarker;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy::winit::WINIT_WINDOWS;

const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// Sets the icon once the primary window exists. Windows are created after
/// startup, so this runs each frame until it succeeds.
pub fn set(
    mut done: Local<bool>,
    primary: Query<Entity, With<PrimaryWindow>>,
    _main_thread: NonSendMarker,
) {
    if *done {
        return;
    }
    let Ok(entity) = primary.single() else {
        return;
    };
    WINIT_WINDOWS.with_borrow(|windows| {
        let Some(window) = windows.get_window(entity) else {
            return;
        };
        *done = true;
        match decode() {
            Ok(icon) => window.set_window_icon(Some(icon)),
            Err(err) => warn!("window icon: {err}"),
        }
    });
}

fn decode() -> Result<winit::window::Icon, Box<dyn std::error::Error>> {
    let image =
        image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png)?.into_rgba8();
    let (width, height) = image.dimensions();
    Ok(winit::window::Icon::from_rgba(
        image.into_raw(),
        width,
        height,
    )?)
}
