//! Sunlit, a small 3D scene: a block on a lawn, under a sun that casts shadows.
//!
//! Meadow is 2D, so this scene is what exercises shots of a 3D game. The
//! camera looks straight down the lawn's middle, so two lawn points mirrored across it
//! are shaded alike unless a shadow falls on one.

use bevy::{app::PluginGroupBuilder, prelude::*};

/// Where on the lawn the block's shadow falls, when the sun casts shadows.
pub const IN_SHADOW: Vec3 = Vec3::new(-1.6, 0.0, 0.0);

/// [`IN_SHADOW`] mirrored across the camera's view, in full sun.
pub const IN_SUN: Vec3 = Vec3::new(1.6, 0.0, 0.0);

/// The scene built on `plugins`: `DefaultPlugins.build()` for a window, or
/// `bevy_birdwatch::headless(DefaultPlugins.build(), default())` for a driven run. The sun casts
/// shadows when `shadows` holds.
pub fn app(plugins: PluginGroupBuilder, shadows: bool) -> App {
    let mut app = App::new();
    app.add_plugins(plugins).add_systems(Startup, move |commands: Commands, meshes: ResMut<Assets<Mesh>>, materials: ResMut<Assets<StandardMaterial>>| {
        spawn(commands, meshes, materials, shadows);
    });
    app
}

fn spawn(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>, shadows: bool) {
    commands.spawn((Camera3d::default(), Transform::from_xyz(0.0, 5.0, 7.0).looking_at(Vec3::ZERO, Vec3::Y)));
    // The sun shines along -x, so the block's shadow falls on the lawn's -x side.
    commands.spawn((
        DirectionalLight { shadow_maps_enabled: shadows, ..default() },
        Transform::from_xyz(5.0, 4.0, 0.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // A fully rough lawn without reflectance shades by the sun's angle alone, which is the
    // same at both mirrored points, so only a shadow can tell them apart.
    let lawn = StandardMaterial { base_color: Color::srgb(0.5, 0.8, 0.4), perceptual_roughness: 1.0, reflectance: 0.0, ..default() };
    commands.spawn((Mesh3d(meshes.add(Plane3d::default().mesh().size(8.0, 8.0))), MeshMaterial3d(materials.add(lawn))));
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(1.0, 2.0, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.9, 0.5, 0.2))),
        Transform::from_xyz(0.0, 1.0, 0.0),
    ));
}
