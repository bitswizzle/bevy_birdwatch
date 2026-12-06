//! Shots of the sunlit scene, whose sun casts shadows.

use bevy::{
    camera::{ImageRenderTarget, RenderTarget, ShadowLodOrigin},
    ecs::system::RunSystemOnce,
    light::get_shadow_lod_origin,
    prelude::*,
    render::render_resource::TextureFormat,
    window::WindowRef,
};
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

/// Point and spot lights, whose shadows take the LOD origin.
type Lights = Or<(With<PointLight>, With<SpotLight>)>;

/// The entity Bevy takes point and spot light shadows' level-of-detail origin from in the
/// world `bw` drives, by bevy_light's own choice.
fn shadow_lod_origin(bw: &mut Driver) -> Option<Entity> {
    bw.world_mut()
        .run_system_once(
            |mut cameras: Query<(Entity, &RenderTarget), With<Camera>>,
             mut origins: Query<Entity, With<ShadowLodOrigin>>,
             mut lights: Query<Entity, Lights>| {
                get_shadow_lod_origin(cameras.transmute_lens_filtered(), origins.transmute_lens_filtered(), lights.transmute_lens_filtered())
            },
        )
        .unwrap()
}

/// The cameras of [`with_texture_cameras`], in entity order.
#[derive(Resource, Clone, Copy)]
struct Cameras {
    /// Renders to a texture.
    lower: Entity,
    /// Renders to the primary window.
    window: Entity,
    /// Renders to a texture of its own.
    higher: Entity,
}

/// A driven run of the sunlit scene with two more cameras, stepped until its frame drew.
fn with_texture_cameras() -> Result<(Driver, Cameras), DriveError> {
    let mut app = sunlit::app(headless(DefaultPlugins.build(), default()), false);
    app.add_systems(PostStartup, place_cameras);
    let mut bw = Driver::new(app)?;
    bw.step(1)?.step_until_drawn(60)?;
    bw.shot()?;
    let cameras = *bw.world().resource::<Cameras>();
    Ok((bw, cameras))
}

/// Adds two cameras beside the scene's and gives the three their targets by entity, before
/// any of them renders: the middle one renders to the primary window, and the others to
/// 64 by 64 textures. Bevy does not hand out entities in spawn order, so the targets wait
/// until all three entities exist. Moving a camera that had rendered to the window onto a
/// texture left it a depth attachment of the window's size beside the texture's colour,
/// which Vulkan's validation layer rejects.
fn place_cameras(world: &mut World) {
    let scene = world.query_filtered::<Entity, With<Camera>>().single(world).unwrap();
    let mut entities = [scene, world.spawn_empty().id(), world.spawn_empty().id()];
    entities.sort();
    let [lower, window, higher] = entities;
    // Orders of their own keep the added cameras apart from the scene's while all draw
    // offscreen, which Bevy otherwise warns about.
    for (order, entity) in (1..).zip([lower, window, higher]) {
        let target = if entity == window {
            RenderTarget::Window(WindowRef::Primary)
        } else {
            let image = world.resource_mut::<Assets<Image>>().add(Image::new_target_texture(64, 64, TextureFormat::Rgba8UnormSrgb, None));
            RenderTarget::Image(ImageRenderTarget { handle: image, scale_factor: 1.0 })
        };
        if entity == scene {
            world.entity_mut(entity).insert(target);
        } else {
            world.entity_mut(entity).insert((Camera3d::default(), Camera { order, ..default() }, target));
        }
    }
    world.insert_resource(Cameras { lower, window, higher });
}

/// Pins #77: in a window, Bevy takes the shadow LOD origin from the lowest camera on a
/// window, so the window camera beats a lower camera that renders to a texture
/// (bevy_light 0.20, `get_shadow_lod_origin`). A driven run, whose window camera draws
/// offscreen, chooses the same camera, and moves to a lower camera the game puts on the
/// window, as Bevy would.
#[test]
fn driven_runs_take_shadow_lod_origin_from_the_window_camera() -> Result<(), DriveError> {
    let (mut bw, cameras) = with_texture_cameras()?;
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.window));
    bw.world_mut().entity_mut(cameras.lower).insert(RenderTarget::Window(WindowRef::Primary));
    bw.step(1)?;
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.lower));
    assert!(!bw.world().entity(cameras.window).contains::<ShadowLodOrigin>(), "the window camera kept its marker");
    Ok(())
}

/// Pins #77: a `ShadowLodOrigin` the game places wins over birdwatch's choice, from the
/// moment the game inserts it. On a higher entity, birdwatch's marker goes, since Bevy
/// takes the lowest marked entity. On the camera birdwatch chose, the marker becomes the
/// game's, and stays when a lower camera joins the window.
#[test]
fn a_game_s_own_shadow_lod_origin_wins() -> Result<(), DriveError> {
    let (mut bw, cameras) = with_texture_cameras()?;
    bw.world_mut().entity_mut(cameras.higher).insert(ShadowLodOrigin);
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.higher));
    bw.step(1)?;
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.higher));
    bw.world_mut().entity_mut(cameras.higher).remove::<ShadowLodOrigin>();
    bw.step(1)?;
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.window));
    bw.world_mut().entity_mut(cameras.window).insert(ShadowLodOrigin);
    bw.world_mut().entity_mut(cameras.lower).insert(RenderTarget::Window(WindowRef::Primary));
    bw.step(1)?;
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.window));
    Ok(())
}

/// Pins #77 against a game that answers birdwatch's own marker: an observer that marks
/// the higher camera whenever another entity gets `ShadowLodOrigin` runs inside
/// birdwatch's insert, and its marker wins once the step is over. Birdwatch's marker on
/// the lower camera stayed, and Bevy's lowest-entity rule took it.
#[test]
fn a_game_s_marker_placed_in_answer_to_birdwatch_s_wins() -> Result<(), DriveError> {
    let (mut bw, cameras) = with_texture_cameras()?;
    bw.world_mut().add_observer(move |insert: On<Insert<ShadowLodOrigin>>, mut commands: Commands| {
        if insert.entity != cameras.higher { commands.entity(cameras.higher).insert(ShadowLodOrigin); }
    });
    // Birdwatch moves its marker to the lower camera once it joins the window.
    bw.world_mut().entity_mut(cameras.lower).insert(RenderTarget::Window(WindowRef::Primary));
    bw.step(1)?;
    assert_eq!(shadow_lod_origin(&mut bw), Some(cameras.higher));
    assert!(!bw.world().entity(cameras.lower).contains::<ShadowLodOrigin>(), "birdwatch's marker stayed on the lower camera");
    Ok(())
}
