//! On-screen fish. Open an audio file from the audio panel, or name one as
//! the first argument. If the worker has analysed the file, the fish sings
//! and dances to it; otherwise its joints are driven by hand from a panel.
//!
//! Drag to turn the camera, drag with the middle button to slide the view,
//! scroll to zoom.

mod audio;
mod camera;
mod capture;
mod fish;
mod icon;
mod link;
mod panel;
mod rig;
mod timeline;

use bevy::prelude::*;
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Karpaoke".into(),
                // The Wayland app ID and X11 class: GNOME and other Wayland
                // desktops find the icon through `karpaoke.desktop`.
                name: Some("karpaoke".into()),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .init_resource::<rig::Rig>()
        .init_resource::<camera::SceneArea>()
        .init_resource::<audio::panel::AudioPanel>()
        .init_resource::<link::Link>()
        .add_systems(
            Startup,
            (
                fish::spawn_scene,
                camera::spawn,
                audio::panel::open_from_args,
                capture::limits_from_env,
            ),
        )
        .add_systems(
            Update,
            (
                (
                    link::exchange,
                    rig::step_actuators,
                    fish::sync_fish,
                    fish::pose_joints,
                )
                    .chain(),
                camera::orbit,
                camera::fit_scene,
                icon::set,
                capture::play_from_env,
                capture::screenshot_from_env,
            ),
        )
        .add_systems(
            EguiPrimaryContextPass,
            (
                timeline::draw,
                panel::draw,
                audio::panel::draw,
                link::send_changes,
            )
                .chain(),
        )
        .run();
}
