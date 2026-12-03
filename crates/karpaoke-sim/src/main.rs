//! On-screen fish. For now its joints are driven by hand from a panel.
//! Drag to turn the camera, scroll to zoom.

mod camera;
mod fish;
mod panel;
mod rig;

use bevy::prelude::*;
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Karpaoke".into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .insert_resource(Time::<Fixed>::from_hz(rig::STEP_HZ))
        .init_resource::<rig::Rig>()
        .add_systems(Startup, (fish::spawn_scene, camera::spawn))
        .add_systems(FixedUpdate, rig::step_actuators)
        .add_systems(Update, (fish::pose_joints, camera::orbit))
        .add_systems(EguiPrimaryContextPass, panel::draw)
        .run();
}
