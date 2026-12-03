//! Camera that orbits the fish: drag with the left button to turn, scroll to
//! zoom.

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy_egui::input::EguiWantsInput;

/// Radians of orbit per pixel of drag.
const TURN_SPEED: f32 = 0.005;
/// Fraction of the distance covered per scrolled line.
const ZOOM_SPEED: f32 = 0.1;
/// Pixels of trackpad scroll that count as one line.
const PIXELS_PER_LINE: f32 = 40.0;
/// Just short of straight up or down, where the view would flip.
const MAX_PITCH: f32 = 1.5;
const DISTANCE_RANGE: (f32, f32) = (1.0, 20.0);

/// A camera placed by its angles and distance from the origin.
#[derive(Component)]
pub struct OrbitCamera {
    /// Radians around the vertical axis. Zero looks at the plaque head on.
    yaw: f32,
    /// Radians above the horizon.
    pitch: f32,
    distance: f32,
}

impl OrbitCamera {
    fn transform(&self) -> Transform {
        let rotation = Quat::from_euler(EulerRot::YXZ, self.yaw, -self.pitch, 0.0);
        Transform::from_translation(rotation * Vec3::Z * self.distance).with_rotation(rotation)
    }
}

pub fn spawn(mut commands: Commands) {
    let orbit = OrbitCamera {
        yaw: -0.3,
        pitch: 0.15,
        distance: 4.2,
    };
    commands.spawn((Camera3d::default(), orbit.transform(), orbit));
}

pub fn orbit(
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    egui: Res<EguiWantsInput>,
    mut dragging: Local<bool>,
    mut cameras: Query<(&mut OrbitCamera, &mut Transform)>,
) {
    // A drag belongs to whatever it started on, so one that begins on the
    // panel never turns the camera, and one that begins on the scene keeps
    // turning it while crossing the panel.
    if buttons.just_pressed(MouseButton::Left) && !egui.wants_any_pointer_input() {
        *dragging = true;
    }
    if !buttons.pressed(MouseButton::Left) {
        *dragging = false;
    }

    let turn = if *dragging { motion.delta } else { Vec2::ZERO };
    let lines = if egui.wants_any_pointer_input() {
        0.0
    } else {
        match scroll.unit {
            MouseScrollUnit::Line => scroll.delta.y,
            MouseScrollUnit::Pixel => scroll.delta.y / PIXELS_PER_LINE,
        }
    };
    if turn == Vec2::ZERO && lines == 0.0 {
        return;
    }

    for (mut orbit, mut transform) in &mut cameras {
        // The scene follows the pointer, so the camera goes the other way.
        orbit.yaw -= turn.x * TURN_SPEED;
        orbit.pitch = (orbit.pitch + turn.y * TURN_SPEED).clamp(-MAX_PITCH, MAX_PITCH);
        orbit.distance =
            (orbit.distance * (1.0 - lines * ZOOM_SPEED)).clamp(DISTANCE_RANGE.0, DISTANCE_RANGE.1);
        *transform = orbit.transform();
    }
}
