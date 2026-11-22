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

/// The lawn's brightness in shadow and in sun, in a shot of the sunlit scene once
/// everything it draws is ready. A first shot comes two steps in, as #76 took it, while
/// most pipelines still compile, so settling renders the unchanged frame many times.
fn shoot(shadows: bool) -> Result<(u32, u32), DriveError> {
    let mut bw = Driver::new(sunlit::app(headless(DefaultPlugins.build()), shadows))?;
    bw.step(2)?;
    bw.shot()?;
    // The scene's 3D pipelines took about 90 driven steps to compile.
    bw.step_until_drawn(600)?;
    let shot = bw.shot()?;
    Ok((lawn_at(&mut bw, &shot, IN_SHADOW), lawn_at(&mut bw, &shot, IN_SUN)))
}

/// Pins #76: shots of a scene whose directional light casts shadows return images, the
/// game steps on after them, and the block's shadow darkens the lawn in the last one.
/// Bevy's light extraction dropped the light's shadow-map entities when a shot rendered
/// the unchanged frame again, and the shadow pass panicked. The same scene without
/// shadows shades both points alike, so the dark lawn is the shadow and not the light's
/// angle.
#[test]
fn a_shot_shows_a_directional_light_s_shadow() -> Result<(), DriveError> {
    let (shade, sun) = shoot(true)?;
    assert!(shade * 2 < sun, "no shadow on the lawn: {shade} in shadow, {sun} in sun");
    let (left, right) = shoot(false)?;
    assert!(left.abs_diff(right) * 10 < right, "the lawn's points differ without shadows: {left} and {right}");
    Ok(())
}

/// Pins the fix for point and spot lights, whose shadows Bevy extracts the same way as a
/// directional light's: shots of a scene with both, casting shadows, return images.
#[test]
fn shots_survive_point_and_spot_light_shadows() -> Result<(), DriveError> {
    let mut app = sunlit::app(headless(DefaultPlugins.build()), false);
    app.add_systems(Startup, |mut commands: Commands| {
        commands.spawn((PointLight { shadow_maps_enabled: true, ..default() }, Transform::from_xyz(-2.0, 3.0, 1.0)));
        commands.spawn((SpotLight { shadow_maps_enabled: true, ..default() }, Transform::from_xyz(2.0, 3.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y)));
    });
    let mut bw = Driver::new(app)?;
    bw.step(2)?;
    bw.shot()?;
    bw.step_until_drawn(600)?;
    bw.shot()?;
    Ok(())
}

/// How many lights' lists of shadowed meshes the game saw changed on its last step.
#[derive(Resource, Default)]
struct SeenChanged(usize);

/// Whether the render's extraction writes every spot light's list of shadowed meshes, as a
/// game's own extract function may.
#[derive(Resource, Default)]
struct WriteOnExtract(bool);

/// Pins that a shot leaves the game the changes it would see without one. The lists of a
/// point and a spot light that cast no shadows, which no step changes, still read as
/// unchanged on the step after a shot: the shot marks them changed to render the frame
/// again, and a mark that stayed reached `Changed` filters as a change no step made. A
/// write to a list during the shot's render still reads as changed, since undoing the
/// marks must not undo it.
#[test]
fn a_shot_leaves_the_game_its_own_changes() -> Result<(), DriveError> {
    use bevy::{camera::visibility::{CubemapVisibleEntities, VisibleMeshEntities}, render::RenderApp};
    let mut app = sunlit::app(headless(DefaultPlugins.build()), false);
    app.init_resource::<SeenChanged>().init_resource::<WriteOnExtract>();
    app.add_systems(Startup, |mut commands: Commands| {
        commands.spawn((PointLight::default(), Transform::from_xyz(-2.0, 3.0, 1.0)));
        commands.spawn((SpotLight::default(), Transform::from_xyz(2.0, 3.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y)));
    });
    app.add_systems(Update, |cubemaps: Query<(), Changed<CubemapVisibleEntities>>, spots: Query<(), Changed<VisibleMeshEntities>>, mut seen: ResMut<SeenChanged>| {
        seen.0 = cubemaps.iter().count() + spots.iter().count();
    });
    let render = app.sub_app_mut(RenderApp);
    let mut extract = render.take_extract().unwrap();
    render.set_extract(move |main, render| {
        if main.resource::<WriteOnExtract>().0 {
            for mut list in main.query::<&mut VisibleMeshEntities>().iter_mut(main) { list.set_changed(); }
        }
        extract(main, render);
    });
    let mut bw = Driver::new(app)?;
    bw.step(3)?;
    assert_eq!(bw.world().resource::<SeenChanged>().0, 0, "the lists changed without a shot");
    bw.shot()?;
    bw.step(1)?;
    assert_eq!(bw.world().resource::<SeenChanged>().0, 0, "the shot's marks reached the game");

    bw.world_mut().resource_mut::<WriteOnExtract>().0 = true;
    bw.shot()?;
    bw.world_mut().resource_mut::<WriteOnExtract>().0 = false;
    bw.step(1)?;
    assert_eq!(bw.world().resource::<SeenChanged>().0, 1, "undoing the marks undid the spot light's write");
    Ok(())
}
