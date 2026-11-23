//! Shots of the sunlit scene, whose sun casts shadows.

use bevy::prelude::*;
use bevy_birdwatch::{headless, DriveError, Driver};
use sunlit::{IN_SHADOW, IN_SUN};

/// The brightness, 0 to 255 summed over red, green and blue, of the lawn at `point` in a
/// shot of the scene `bw` drives.
fn lawn_at(bw: &mut Driver, shot: &Image, point: Vec3) -> u32 {
    let (camera, transform) = bw.world_mut().query::<(&Camera, &GlobalTransform)>().single(bw.world()).unwrap();
    let at = camera.world_to_viewport(transform, point).unwrap().as_uvec2();
    let i = ((at.y * shot.width() + at.x) * 4) as usize;
    shot.data.as_ref().unwrap()[i..i + 3].iter().map(|&c| u32::from(c)).sum()
}

/// The lawn's brightness in shadow and in sun, in a shot two steps in, as #76 took it.
/// Pins #80 for a 3D scene: the second step's frame is complete, though its 40-odd
/// pipelines compiled on the task pool for about 90 steps before driven runs compiled
/// them synchronously.
fn shoot(shadows: bool) -> Result<(u32, u32), DriveError> {
    let mut bw = Driver::new(sunlit::app(headless(DefaultPlugins.build(), default()), shadows))?;
    bw.step(2)?;
    assert_eq!(bw.step_until_drawn(0)?, 0, "the second frame lacked a pipeline");
    let shot = bw.shot()?;
    bw.step(1)?;
    Ok((lawn_at(&mut bw, &shot, IN_SHADOW), lawn_at(&mut bw, &shot, IN_SUN)))
}

/// Pins #76: a shot of a scene whose directional light casts shadows returns an image,
/// the game steps on after it, and the block's shadow darkens the lawn. A shot that
/// rendered the unchanged frame again made Bevy's light extraction drop the light's
/// shadow-map entities, and the shadow pass panicked. The same scene without shadows
/// shades both points alike, so the dark lawn is the shadow and not the light's angle.
#[test]
fn a_shot_shows_a_directional_light_s_shadow() -> Result<(), DriveError> {
    let (shade, sun) = shoot(true)?;
    assert!(shade * 2 < sun, "no shadow on the lawn: {shade} in shadow, {sun} in sun");
    let (left, right) = shoot(false)?;
    assert!(left.abs_diff(right) * 10 < right, "the lawn's points differ without shadows: {left} and {right}");
    Ok(())
}

/// Pins #76 for point and spot lights, whose shadows Bevy extracts the same way as a
/// directional light's: shots of a scene with both casting shadows return images, and
/// the game steps on between them.
#[test]
fn shots_survive_point_and_spot_light_shadows() -> Result<(), DriveError> {
    let mut app = sunlit::app(headless(DefaultPlugins.build(), default()), false);
    app.add_systems(Startup, |mut commands: Commands| {
        commands.spawn((PointLight { shadow_maps_enabled: true, ..default() }, Transform::from_xyz(-2.0, 3.0, 1.0)));
        commands.spawn((SpotLight { shadow_maps_enabled: true, ..default() }, Transform::from_xyz(2.0, 3.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y)));
    });
    let mut bw = Driver::new(app)?;
    bw.step(2)?;
    bw.shot()?;
    bw.step(1)?;
    bw.shot()?;
    Ok(())
}
