//! A game's own shaders: one whose file arrives after the frame that first needs it, and
//! one that fails to compile.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use bevy::{
    asset::io::{AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, VecReader},
    pbr::{Material, MaterialPlugin},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};
use bevy_birdwatch::{headless, DriveError, Driver, ShotOptions};

/// A shader that paints everything magenta. It imports nothing, so the file alone is all
/// the frame waits for.
const MAGENTA: &str = "@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.0, 1.0, 1.0);
}
";

/// A shader that does not compile: `colour` is not defined.
const BROKEN: &str = "@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return colour;
}
";

/// Set once the held-back shader file may load.
static RELEASED: AtomicBool = AtomicBool::new(false);

/// An asset source of one shader file: [`MAGENTA`], which loads only once [`RELEASED`] is
/// set, as a file on a slow disk would, or [`BROKEN`] at once.
struct Source {
    held_back: bool,
}

impl AssetReader for Source {
    async fn read<'a>(&'a self, _path: &'a Path) -> Result<VecReader, AssetReaderError> {
        if !self.held_back { return Ok(VecReader::new(BROKEN.as_bytes().to_vec())); }
        // Yields rather than sleeps: a sleep would hold an IO thread, and with one core
        // Bevy's IO pool has one, so every other load, Bevy's own shaders too, would wait.
        while !RELEASED.load(Ordering::SeqCst) { bevy::tasks::futures_lite::future::yield_now().await; }
        Ok(VecReader::new(MAGENTA.as_bytes().to_vec()))
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<VecReader, AssetReaderError> {
        Err(AssetReaderError::NotFound(path.to_path_buf()))
    }

    async fn read_directory<'a>(&'a self, path: &'a Path) -> Result<Box<PathStream>, AssetReaderError> {
        Err(AssetReaderError::NotFound(path.to_path_buf()))
    }

    async fn is_directory<'a>(&'a self, _path: &'a Path) -> Result<bool, AssetReaderError> {
        Ok(false)
    }
}

/// A material drawn by the held-back shader.
#[derive(Asset, TypePath, AsBindGroup, Clone, Default)]
struct Magenta {}

impl Material for Magenta {
    fn fragment_shader() -> ShaderRef {
        "held-back://magenta.wgsl".into()
    }
}

/// A material drawn by the broken shader.
#[derive(Asset, TypePath, AsBindGroup, Clone, Default)]
struct Broken {}

impl Material for Broken {
    fn fragment_shader() -> ShaderRef {
        "broken://broken.wgsl".into()
    }
}

/// A 3D scene with the test's asset sources, material `M`, and a camera that looks at the
/// origin from 3 units away. Bevy starts loading a material's shader when the app is
/// built, so a scene holds only the material its test draws.
fn scene<M: Material>() -> App
where
    M::Data: PartialEq + Eq + std::hash::Hash + Clone,
{
    let mut app = App::new();
    // Asset sources are built with `AssetPlugin`, so these come first.
    app.register_asset_source("held-back", AssetSourceBuilder::new(|| Box::new(Source { held_back: true })));
    app.register_asset_source("broken", AssetSourceBuilder::new(|| Box::new(Source { held_back: false })));
    app.add_plugins((headless(DefaultPlugins.build(), default()), MaterialPlugin::<M>::default()));
    app.add_systems(Startup, |mut commands: Commands| {
        commands.spawn((Camera3d::default(), Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y)));
    });
    app
}

/// Adds a cube of `material` at the origin, between steps.
fn add_cube<M: Material>(bw: &mut Driver, material: M) {
    let world = bw.world_mut();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let material = world.resource_mut::<Assets<M>>().add(material);
    world.spawn((Mesh3d(mesh), MeshMaterial3d(material)));
}

/// Pins #80 for a game's own shader whose file loads after the first frame that needs it:
/// that frame lacks it and says so, and the next step waits for the file, so its frame
/// draws the material. The cube comes into a scene that has drawn already, as the review
/// of #80 found: Bevy's one pipeline-queue run a frame only put the failed pipeline back
/// in the queue, and the material drew a frame late. The file is released only after the
/// cube's first frame, so without the step's wait the next step began before it arrived.
#[test]
fn a_shader_file_that_loads_late_draws_on_the_next_step() -> Result<(), DriveError> {
    let mut bw = Driver::new(scene::<Magenta>())?;
    bw.step_until_drawn(10)?;
    add_cube(&mut bw, Magenta {});
    bw.step(1)?;
    assert!(bw.step_until_drawn(0).is_err(), "the cube's first frame drew a shader that had not loaded");
    // The file arrives while the next step runs, as one on a slow disk would.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(200));
        RELEASED.store(true, Ordering::SeqCst);
    });
    bw.step(1)?;
    assert_eq!(bw.step_until_drawn(0)?, 0, "the next frame lacked the shader");
    let shot = bw.shot()?;
    let centre = ((shot.height() / 2 * shot.width() + shot.width() / 2) * 4) as usize;
    let [r, g, b, _] = shot.data.as_ref().unwrap()[centre..centre + 4] else { unreachable!() };
    assert!(r > 150 && g < 100 && b > 150, "the cube is not magenta: {r}, {g}, {b}");
    Ok(())
}

/// Pins #80's review for a shader that fails to compile: Bevy stops retrying its pipeline
/// and drops it from the pipelines it waits on, yet no frame draws what it would. So
/// `step_until_drawn` fails after one step, rather than stepping out its frames, and names
/// the compiler's error, and so does a shot, unless it accepts an undrawn frame. A broken
/// shader once left only a warning in the log while shots saved pictures without what it
/// draws. A shader the game then replaces draws again, which the one step allows.
#[test]
fn a_broken_shader_fails_shots_and_names_its_error() -> Result<(), DriveError> {
    let mut bw = Driver::new(scene::<Broken>())?;
    bw.step_until_drawn(10)?;
    add_cube(&mut bw, Broken {});
    bw.step(1)?;
    let frame = bw.frame();
    let Err(DriveError::Undrawn { failed, .. }) = bw.step_until_drawn(600) else { panic!("a broken shader counted as drawn") };
    assert_eq!(bw.frame(), frame + 1, "step_until_drawn stepped more than the one step a replaced shader needs");
    assert!(failed.len() == 1 && failed[0].contains("colour"), "the error does not name the undefined `colour`: {failed:?}");
    let error = bw.save_shot("broken", ShotOptions::default()).unwrap_err();
    assert!(matches!(&error, DriveError::Undrawn { failed, .. } if failed.len() == 1), "{error:?}");
    assert!(error.to_string().contains("colour"), "{error}");
    assert!(bw.shot().is_err(), "a plain shot took the undrawn frame");
    assert!(bw.save_shot("broken", ShotOptions::default().undrawn())?.exists());
    let broken = bw.world().resource::<AssetServer>().get_path_id("broken://broken.wgsl").expect("the broken shader has an id").typed::<Shader>();
    bw.world_mut().resource_mut::<Assets<Shader>>().insert(broken, Shader::from_wgsl(MAGENTA, "broken://broken.wgsl")).expect("the shader's slot is free");
    bw.step_until_drawn(10)?;
    bw.shot()?;
    Ok(())
}
