//! The fish model: three hinged segments on a plaque, built from primitives.
//!
//! The plaque faces +Z, towards the camera. The fish lies along X with its
//! head at -X.

use bevy::prelude::*;
use karpaoke_core::Joint;

use crate::rig::Rig;

/// A hinge. The entity's rotation is set from the joint's position.
#[derive(Component)]
pub struct Hinge {
    joint: Joint,
    axis: Dir3,
    /// Rotation at full travel, in radians.
    full_travel: f32,
}

pub fn spawn_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let ball = meshes.add(Sphere::new(1.0));
    let block = meshes.add(Cuboid::from_length(1.0));

    let mut colour = |r, g, b| materials.add(Color::srgb(r, g, b));
    let wood = colour(0.35, 0.2, 0.1);
    let scales = colour(0.45, 0.55, 0.35);
    let belly = colour(0.75, 0.75, 0.6);
    let fin = colour(0.3, 0.4, 0.25);
    let white = colour(0.95, 0.95, 0.95);
    let black = colour(0.02, 0.02, 0.02);

    // A primitive stretched into shape.
    let part = |mesh: &Handle<Mesh>, material: &Handle<StandardMaterial>, at: Vec3, size: Vec3| {
        (
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(at).with_scale(size),
        )
    };

    commands.spawn(part(
        &block,
        &wood,
        vec3(0.0, 0.0, -0.3),
        vec3(2.8, 1.5, 0.1),
    ));
    commands.spawn(part(&ball, &scales, Vec3::ZERO, vec3(0.65, 0.4, 0.22)));

    // Head: swings out from the plaque towards the viewer.
    commands
        .spawn((
            Hinge {
                joint: Joint::Head,
                axis: Dir3::Y,
                full_travel: 60f32.to_radians(),
            },
            Transform::from_xyz(-0.45, 0.0, 0.0),
            Visibility::default(),
        ))
        .with_children(|head| {
            head.spawn(part(
                &ball,
                &scales,
                vec3(-0.3, 0.04, 0.0),
                vec3(0.42, 0.33, 0.2),
            ));
            head.spawn(part(
                &ball,
                &white,
                vec3(-0.42, 0.14, 0.16),
                Vec3::splat(0.06),
            ));
            head.spawn(part(
                &ball,
                &black,
                vec3(-0.43, 0.14, 0.2),
                Vec3::splat(0.03),
            ));

            // Jaw: drops open.
            head.spawn((
                Hinge {
                    joint: Joint::Mouth,
                    axis: Dir3::Z,
                    full_travel: 30f32.to_radians(),
                },
                Transform::from_xyz(-0.3, -0.12, 0.0),
                Visibility::default(),
            ))
            .with_children(|jaw| {
                jaw.spawn(part(
                    &ball,
                    &belly,
                    vec3(-0.2, -0.03, 0.0),
                    vec3(0.26, 0.07, 0.15),
                ));
            });
        });

    // Tail: flaps out from the plaque.
    commands
        .spawn((
            Hinge {
                joint: Joint::Tail,
                axis: Dir3::NEG_Y,
                full_travel: 50f32.to_radians(),
            },
            Transform::from_xyz(0.45, 0.0, 0.0),
            Visibility::default(),
        ))
        .with_children(|tail| {
            tail.spawn(part(
                &ball,
                &scales,
                vec3(0.3, 0.0, 0.0),
                vec3(0.38, 0.22, 0.13),
            ));
            tail.spawn(part(
                &block,
                &fin,
                vec3(0.75, 0.0, 0.0),
                vec3(0.3, 0.6, 0.04),
            ));
        });

    commands.spawn((
        DirectionalLight {
            illuminance: 8000.0,
            ..default()
        },
        Transform::from_xyz(2.0, 3.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(-1.2, 0.6, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

pub fn pose_joints(rig: Res<Rig>, mut hinges: Query<(&Hinge, &mut Transform)>) {
    for (hinge, mut transform) in &mut hinges {
        let angle = rig.position(hinge.joint) * hinge.full_travel;
        transform.rotation = Quat::from_axis_angle(*hinge.axis, angle);
    }
}
