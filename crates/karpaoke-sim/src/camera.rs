//! Camera that orbits the fish: drag with the left button to turn, with the
//! middle button to slide the view, and scroll to zoom.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{CameraOutputMode, Viewport};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy::render::render_resource::BlendState;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use bevy_egui::{EguiGlobalSettings, PrimaryEguiContext};

/// Radians of orbit per pixel of drag.
const TURN_SPEED: f32 = 0.005;
/// Fraction of the distance covered per scrolled line.
const ZOOM_SPEED: f32 = 0.1;
/// Pixels of trackpad scroll that count as one line.
const PIXELS_PER_LINE: f32 = 40.0;
/// The camera's vertical field of view is Bevy's default, 45 degrees; this
/// is the tangent of half of it.
const HALF_FOV_TAN: f32 = 0.4142;
/// Room left around the fish when the camera frames them.
const FRAMING_MARGIN: f32 = 1.15;
/// Just short of straight up or down, where the view would flip.
const MAX_PITCH: f32 = 1.5;
const DISTANCE_RANGE: (f32, f32) = (1.0, 30.0);
/// Close enough to fill the view with one fish.
const DEFAULT_DISTANCE: f32 = 4.2;

/// A camera placed by its angles and distance from the point it looks at.
#[derive(Component)]
pub struct OrbitCamera {
    /// The point the camera looks at and turns around.
    focus: Vec3,
    /// Radians around the vertical axis. Zero looks at the plaque head on.
    yaw: f32,
    /// Radians above the horizon.
    pitch: f32,
    distance: f32,
}

impl OrbitCamera {
    fn transform(&self) -> Transform {
        let rotation = Quat::from_euler(EulerRot::YXZ, self.yaw, -self.pitch, 0.0);
        Transform::from_translation(self.focus + rotation * Vec3::Z * self.distance)
            .with_rotation(rotation)
    }

    /// Whether every corner of a wall of fish `extent` in size, centred on
    /// the origin, falls inside a view `aspect` times as wide as it is tall.
    fn sees_all(&self, extent: Vec2, aspect: f32) -> bool {
        let to_camera = self.transform().to_matrix().inverse();
        let reach = extent / 2.0 * FRAMING_MARGIN;
        [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)]
            .into_iter()
            .all(|(x, y)| {
                let corner = to_camera.transform_point3(vec3(x * reach.x, y * reach.y, 0.0));
                // The camera looks down its own -Z.
                let half_height = -corner.z * HALF_FOV_TAN;
                corner.z < 0.0
                    && corner.x.abs() <= half_height * aspect
                    && corner.y.abs() <= half_height
            })
    }
}

/// The part of the window the fish is drawn in: everything not covered by
/// panels docked to the window's edges.
#[derive(Resource, Default)]
pub struct SceneArea {
    /// Height of the panel docked to the bottom edge, in logical pixels.
    pub bottom_panel: f32,
    /// Width and height of the wall of fish, in world units.
    pub extent: Vec2,
}

pub fn spawn(mut commands: Commands, mut egui_settings: ResMut<EguiGlobalSettings>) {
    let orbit = OrbitCamera {
        focus: Vec3::ZERO,
        yaw: -0.3,
        pitch: 0.15,
        distance: DEFAULT_DISTANCE,
    };
    commands.spawn((Camera3d::default(), orbit.transform(), orbit));

    // The panels get a camera of their own covering the whole window, drawn
    // over the scene. Otherwise they would shrink along with the scene
    // camera when it makes room for them.
    egui_settings.auto_create_primary_context = false;
    commands.spawn((
        PrimaryEguiContext,
        Camera2d,
        RenderLayers::none(),
        Camera {
            order: 1,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
}

/// Keep the fish in the part of the window the docked panels leave free,
/// and step back far enough to see all the fish when their number changes.
pub fn fit_scene(
    area: Res<SceneArea>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&mut Camera, &mut OrbitCamera, &mut Transform)>,
    mut framed: Local<(Vec2, UVec2)>,
) {
    let (mut camera, mut orbit, mut transform) = camera.into_inner();
    let covered = (area.bottom_panel * window.scale_factor()) as u32;
    let size = UVec2::new(
        window.physical_width(),
        window.physical_height().saturating_sub(covered),
    );
    // A viewport with no area is an error; leave the last good one.
    if size.x == 0 || size.y == 0 {
        return;
    }
    let viewport = Viewport {
        physical_position: UVec2::ZERO,
        physical_size: size,
        ..default()
    };
    let unchanged = camera
        .viewport
        .as_ref()
        .is_some_and(|current| current.physical_size == size);
    if !unchanged {
        camera.viewport = Some(viewport);
    }

    // Only when the fish or the space for them changes, so zooming by hand is
    // left alone otherwise.
    if *framed != (area.extent, size) {
        *framed = (area.extent, size);
        let aspect = size.x as f32 / size.y as f32;
        orbit.focus = Vec3::ZERO;
        orbit.distance = DEFAULT_DISTANCE;
        // Seen from an angle the near side looms large, so there is no
        // simple formula: step back until every corner is in view.
        while orbit.distance < DISTANCE_RANGE.1 && !orbit.sees_all(area.extent, aspect) {
            orbit.distance *= 1.05;
        }
        *transform = orbit.transform();
    }
}

pub fn orbit(
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    egui: Res<EguiWantsInput>,
    mut turning: Local<bool>,
    mut sliding: Local<bool>,
    mut cameras: Query<(&Camera, &mut OrbitCamera, &mut Transform)>,
) {
    // A drag belongs to whatever it started on, so one that begins on the
    // panel never turns the camera, and one that begins on the scene keeps
    // turning it while crossing the panel.
    for (button, dragging) in [
        (MouseButton::Left, &mut *turning),
        (MouseButton::Middle, &mut *sliding),
    ] {
        if buttons.just_pressed(button) && !egui.wants_any_pointer_input() {
            *dragging = true;
        }
        if !buttons.pressed(button) {
            *dragging = false;
        }
    }

    let turn = if *turning { motion.delta } else { Vec2::ZERO };
    let slide = if *sliding { motion.delta } else { Vec2::ZERO };
    let lines = if egui.wants_any_pointer_input() {
        0.0
    } else {
        match scroll.unit {
            MouseScrollUnit::Line => scroll.delta.y,
            MouseScrollUnit::Pixel => scroll.delta.y / PIXELS_PER_LINE,
        }
    };
    if turn == Vec2::ZERO && slide == Vec2::ZERO && lines == 0.0 {
        return;
    }

    for (camera, mut orbit, mut transform) in &mut cameras {
        // The scene follows the pointer, so the camera goes the other way.
        // What is at the focus moves exactly as far as the pointer does.
        let view_height = camera.logical_viewport_size().map_or(1000.0, |size| size.y);
        let per_pixel = 2.0 * orbit.distance * HALF_FOV_TAN / view_height;
        let across = transform.right() * -slide.x + transform.up() * slide.y;
        orbit.focus += across * per_pixel;
        orbit.yaw -= turn.x * TURN_SPEED;
        orbit.pitch = (orbit.pitch + turn.y * TURN_SPEED).clamp(-MAX_PITCH, MAX_PITCH);
        orbit.distance =
            (orbit.distance * (1.0 - lines * ZOOM_SPEED)).clamp(DISTANCE_RANGE.0, DISTANCE_RANGE.1);
        *transform = orbit.transform();
    }
}
