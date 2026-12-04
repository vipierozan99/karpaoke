//! The fish models: each is three hinged segments on a plaque, built from
//! primitives, and they hang in a ring: two side by side, three in a
//! triangle, four in a square, and so on.
//!
//! Each plaque faces +Z, towards the camera. A fish lies along X with its
//! head at -X.

use bevy::prelude::*;
use karpaoke_core::Joint;

use crate::camera::SceneArea;
use crate::rig::{MAX_FISH, Rig};

/// A plaque's width and height. Every part of a fish stays inside it, seen
/// from the front.
const PLAQUE: Vec2 = Vec2::new(2.8, 1.5);
/// The least space left between two plaques.
const GAP: f32 = 0.4;

/// Body colours, so the fish can be told apart. Fish number `i` on screen,
/// in the panel and on the timeline is `i`th here.
pub const FISH_COLOURS: [[f32; 3]; MAX_FISH] = [
    [0.45, 0.55, 0.35],
    [0.35, 0.5, 0.6],
    [0.65, 0.5, 0.3],
    [0.55, 0.4, 0.6],
    [0.6, 0.4, 0.4],
    [0.4, 0.6, 0.55],
];

/// Marks the root of one fish model.
#[derive(Component)]
pub struct Fish;

/// A hinge. The entity's rotation is set from the joint's position.
#[derive(Component)]
pub struct Hinge {
    fish: usize,
    joint: Joint,
    axis: Dir3,
    /// Rotation at full travel, in radians.
    full_travel: f32,
}

/// The meshes and materials every fish is built from.
#[derive(Resource)]
pub struct FishAssets {
    ball: Handle<Mesh>,
    block: Handle<Mesh>,
    wood: Handle<StandardMaterial>,
    belly: Handle<StandardMaterial>,
    white: Handle<StandardMaterial>,
    black: Handle<StandardMaterial>,
    /// Body and fin colour for each place in the ring.
    scales: [Handle<StandardMaterial>; MAX_FISH],
    fins: [Handle<StandardMaterial>; MAX_FISH],
}

pub fn spawn_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mut colour = |r, g, b| materials.add(Color::srgb(r, g, b));
    let assets = FishAssets {
        wood: colour(0.35, 0.2, 0.1),
        belly: colour(0.75, 0.75, 0.6),
        white: colour(0.95, 0.95, 0.95),
        black: colour(0.02, 0.02, 0.02),
        scales: FISH_COLOURS.map(|[r, g, b]| colour(r, g, b)),
        fins: FISH_COLOURS.map(|[r, g, b]| colour(r * 0.7, g * 0.7, b * 0.7)),
        ball: meshes.add(Sphere::new(1.0)),
        block: meshes.add(Cuboid::from_length(1.0)),
    };
    commands.insert_resource(assets);

    commands.spawn((
        DirectionalLight {
            illuminance: 8000.0,
            ..default()
        },
        Transform::from_xyz(2.0, 3.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Keep as many fish models as the rig has fish.
pub fn sync_fish(
    mut commands: Commands,
    rig: Res<Rig>,
    assets: Res<FishAssets>,
    existing: Query<Entity, With<Fish>>,
    mut scene: ResMut<SceneArea>,
) {
    let count = rig.fish_count;
    if existing.iter().count() == count {
        return;
    }
    // Rebuilding the ring is simpler than moving it, and this is rare.
    for fish in &existing {
        commands.entity(fish).despawn();
    }
    let (places, extent) = ring(count);
    for (index, place) in places.into_iter().enumerate() {
        spawn_fish(&mut commands, &assets, index, place);
    }
    scene.extent = extent;
}

/// Where the centre of each of `count` plaques goes on the wall, and the
/// size of the box around them all, which is centred on the origin.
///
/// The plaques sit at the corners of a regular polygon with a flat top,
/// numbered clockwise from the top left. The polygon is the smallest one
/// that leaves [`GAP`] between every two plaques.
fn ring(count: usize) -> (Vec<Vec2>, Vec2) {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};

    let n = count as f32;
    let corners: Vec<Vec2> = (0..count)
        .map(|k| Vec2::from_angle(FRAC_PI_2 + PI / n - TAU * k as f32 / n))
        .collect();
    // Two plaques are clear of each other once they are far enough apart
    // either sideways or up and down. The pair that needs the most room
    // sets the size of the ring.
    let clear = PLAQUE + GAP;
    let mut radius: f32 = 0.0;
    for (i, a) in corners.iter().enumerate() {
        for b in &corners[i + 1..] {
            let apart = (a - b).abs();
            radius = radius.max((clear.x / apart.x).min(clear.y / apart.y));
        }
    }

    let places: Vec<Vec2> = corners.into_iter().map(|c| c * radius).collect();
    let (low, high) = places
        .iter()
        .fold((Vec2::MAX, Vec2::MIN), |(low, high), &p| {
            (low.min(p), high.max(p))
        });
    let centre = (low + high) / 2.0;
    (
        places.into_iter().map(|p| p - centre).collect(),
        high - low + PLAQUE,
    )
}

fn spawn_fish(commands: &mut Commands, assets: &FishAssets, index: usize, place: Vec2) {
    let scales = &assets.scales[index];
    // A primitive stretched into shape.
    let part = |mesh: &Handle<Mesh>, material: &Handle<StandardMaterial>, at: Vec3, size: Vec3| {
        (
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(at).with_scale(size),
        )
    };
    let hinge = |joint, axis, degrees: f32, at: Vec3| {
        (
            Hinge {
                fish: index,
                joint,
                axis,
                full_travel: degrees.to_radians(),
            },
            Transform::from_translation(at),
            Visibility::default(),
        )
    };

    commands
        .spawn((
            Fish,
            Transform::from_translation(place.extend(0.0)),
            Visibility::default(),
        ))
        .with_children(|fish| {
            fish.spawn(part(
                &assets.block,
                &assets.wood,
                vec3(0.0, 0.0, -0.3),
                PLAQUE.extend(0.1),
            ));
            fish.spawn(part(
                &assets.ball,
                scales,
                Vec3::ZERO,
                vec3(0.65, 0.4, 0.22),
            ));

            // Head: swings out from the plaque towards the viewer.
            fish.spawn(hinge(Joint::Head, Dir3::Y, 60.0, vec3(-0.45, 0.0, 0.0)))
                .with_children(|head| {
                    head.spawn(part(
                        &assets.ball,
                        scales,
                        vec3(-0.3, 0.04, 0.0),
                        vec3(0.42, 0.33, 0.2),
                    ));
                    head.spawn(part(
                        &assets.ball,
                        &assets.white,
                        vec3(-0.42, 0.14, 0.16),
                        Vec3::splat(0.06),
                    ));
                    head.spawn(part(
                        &assets.ball,
                        &assets.black,
                        vec3(-0.43, 0.14, 0.2),
                        Vec3::splat(0.03),
                    ));

                    // Jaw: drops open.
                    head.spawn(hinge(Joint::Mouth, Dir3::Z, 30.0, vec3(-0.3, -0.12, 0.0)))
                        .with_children(|jaw| {
                            jaw.spawn(part(
                                &assets.ball,
                                &assets.belly,
                                vec3(-0.2, -0.03, 0.0),
                                vec3(0.26, 0.07, 0.15),
                            ));
                        });
                });

            // Tail: flaps out from the plaque.
            fish.spawn(hinge(Joint::Tail, Dir3::NEG_Y, 50.0, vec3(0.45, 0.0, 0.0)))
                .with_children(|tail| {
                    tail.spawn(part(
                        &assets.ball,
                        scales,
                        vec3(0.3, 0.0, 0.0),
                        vec3(0.38, 0.22, 0.13),
                    ));
                    tail.spawn(part(
                        &assets.block,
                        &assets.fins[index],
                        vec3(0.75, 0.0, 0.0),
                        vec3(0.3, 0.6, 0.04),
                    ));
                });
        });
}

pub fn pose_joints(rig: Res<Rig>, mut hinges: Query<(&Hinge, &mut Transform)>) {
    for (hinge, mut transform) in &mut hinges {
        // A model can outlive its motors by a frame when the count drops.
        let Some(fish) = rig.fish.get(hinge.fish) else {
            continue;
        };
        let angle = fish.position(hinge.joint) * hinge.full_travel;
        transform.rotation = Quat::from_axis_angle(*hinge.axis, angle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaques_never_touch() {
        for count in 1..=MAX_FISH {
            let (places, extent) = ring(count);
            assert_eq!(places.len(), count);
            for (i, a) in places.iter().enumerate() {
                for b in &places[i + 1..] {
                    let apart = (a - b).abs();
                    assert!(
                        apart.x >= PLAQUE.x + GAP - 1e-3 || apart.y >= PLAQUE.y + GAP - 1e-3,
                        "{count} fish: plaques at {a} and {b} are too close"
                    );
                }
                let edge = a.abs() + PLAQUE / 2.0;
                assert!(edge.x <= extent.x / 2.0 + 1e-3 && edge.y <= extent.y / 2.0 + 1e-3);
            }
        }
    }

    #[test]
    fn two_fish_hang_side_by_side_and_four_in_a_square() {
        let (two, _) = ring(2);
        assert!(two[0].x < two[1].x && (two[0].y - two[1].y).abs() < 1e-3);

        let (four, _) = ring(4);
        // Clockwise from the top left.
        assert!(four[0].x < 0.0 && four[0].y > 0.0);
        assert!(four[1].x > 0.0 && four[1].y > 0.0);
        assert!(four[2].x > 0.0 && four[2].y < 0.0);
        assert!(four[3].x < 0.0 && four[3].y < 0.0);
    }
}
