//! The driver core, exercised on Meadow through the public API only.

use std::time::Duration;

use bevy::prelude::*;
use bevy_birdwatch::{diff, headless, Crop, DriveError, Driver, Select, ShotOptions};

mod common;

fn meadow_app() -> App {
    meadow::app(headless(DefaultPlugins.build(), default()))
}

fn game_time(bw: &Driver) -> Duration {
    bw.world().resource::<Time>().elapsed()
}

/// Pins #2's time contract: from `Driver::new`, every step advances game time by exactly
/// the frame time, 1/60 s unless the driver was built with another. Bevy's own first
/// update adds no time, so the driver primes the clock.
#[test]
fn each_step_advances_game_time_by_the_frame_time() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.step(30)?;
    assert_eq!(game_time(&bw), Duration::from_secs_f64(1.0 / 60.0) * 30);
    assert_eq!(bw.frame(), 30);

    let mut slow = Driver::builder(meadow_app()).frame_time(Duration::from_secs_f64(1.0 / 30.0)).build()?;
    slow.step(30)?;
    assert_eq!(game_time(&slow), Duration::from_secs_f64(1.0 / 30.0) * 30);
    Ok(())
}

/// Counts the game's `FixedUpdate` runs.
#[derive(Resource, Default)]
struct FixedRuns(u32);

/// A game on `MinimalPlugins` that counts its `FixedUpdate` runs, driven at `frame_time`.
fn timed_driver(frame_time: Duration) -> Result<Driver, DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<FixedRuns>().add_systems(FixedUpdate, |mut runs: ResMut<FixedRuns>| runs.0 += 1);
    Driver::builder(app).frame_time(frame_time).build()
}

/// Pins #56: a frame time longer than Bevy's 250 ms default `max_delta` still advances
/// game time by the whole frame time, on the first step and later ones, and feeds
/// `FixedUpdate` the whole frame. Before the fix, a 1 s step advanced game time by 250 ms.
#[test]
fn a_long_frame_time_advances_game_time_by_the_whole_frame() -> Result<(), DriveError> {
    let second = Duration::from_secs(1);
    let mut bw = timed_driver(second)?;
    bw.step(1)?;
    assert_eq!(game_time(&bw), second);
    bw.step(2)?;
    assert_eq!(game_time(&bw), second * 3);
    // Bevy's fixed timestep is 1/64 s, so each 1 s step runs it 64 times.
    assert_eq!(bw.world().resource::<FixedRuns>().0, 64 * 3);
    Ok(())
}

/// Pins #73: `set_frame_time` changes the game time each later step advances. A 1 s frame
/// time set mid-run advances game time by the whole second per step, since it raises
/// `max_delta` as `build` does, and `FixedUpdate` gets the whole second too.
#[test]
fn a_frame_time_set_mid_run_advances_each_later_step() -> Result<(), DriveError> {
    let second = Duration::from_secs(1);
    let sixtieth = Duration::from_secs_f64(1.0 / 60.0);
    let mut bw = timed_driver(sixtieth)?;
    bw.step(2)?;
    bw.set_frame_time(second).step(3)?;
    assert_eq!(game_time(&bw), sixtieth * 2 + second * 3);
    let fixed = bw.world().resource::<FixedRuns>().0;
    bw.set_frame_time(Duration::from_millis(1)).step(4)?;
    assert_eq!(game_time(&bw), sixtieth * 2 + second * 3 + Duration::from_millis(4));
    assert!((64 * 3..=64 * 3 + 2).contains(&fixed), "{fixed} FixedUpdate runs, not about 64 a second");
    Ok(())
}

/// Pins #56's limits: a `max_delta` the game set above the frame time stays, and pause
/// and relative speed scale game time as they do in Bevy.
#[test]
fn a_long_frame_time_keeps_the_games_time_settings() -> Result<(), DriveError> {
    let second = Duration::from_secs(1);
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.world_mut().resource_mut::<Time<Virtual>>().set_max_delta(second * 5);
    let mut larger = Driver::builder(app).frame_time(second * 2).build()?;
    assert_eq!(larger.world().resource::<Time<Virtual>>().max_delta(), second * 5);
    larger.step(1)?;
    assert_eq!(game_time(&larger), second * 2);

    let mut paused = timed_driver(second)?;
    paused.world_mut().resource_mut::<Time<Virtual>>().pause();
    paused.step(2)?;
    assert_eq!(game_time(&paused), Duration::ZERO);
    assert_eq!(paused.world().resource::<FixedRuns>().0, 0);
    paused.world_mut().resource_mut::<Time<Virtual>>().unpause();
    paused.step(1)?;
    assert_eq!(game_time(&paused), second);

    let mut half = timed_driver(second)?;
    half.world_mut().resource_mut::<Time<Virtual>>().set_relative_speed(0.5);
    half.step(2)?;
    assert_eq!(game_time(&half), second);
    Ok(())
}

/// Counts the game's `Update` runs.
#[derive(Resource, Default)]
struct UpdateRuns(u32);

/// Pins that a zero frame time still drives the game: each step runs `Update` with game
/// time frozen, as it did before #56 raised `max_delta`, which Bevy refuses to set to zero.
#[test]
fn a_zero_frame_time_steps_with_game_time_frozen() -> Result<(), DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<UpdateRuns>().add_systems(Update, |mut runs: ResMut<UpdateRuns>| runs.0 += 1);
    let mut bw = Driver::builder(app).frame_time(Duration::ZERO).build()?;
    bw.step(3)?;
    assert_eq!(game_time(&bw), Duration::ZERO);
    assert_eq!(bw.world().resource::<UpdateRuns>().0, 3, "Update ran once a step");
    // Three frame times of zero would make every step a stall. The threshold takes the
    // 1 ms a recording plays such a step for, so only steps of 3 ms or more count. A
    // loaded test machine can make a step that long, so the test pins the rule rather
    // than an empty list.
    bw.step(27)?;
    let out = bw.out().to_path_buf();
    drop(bw);
    let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap();
    let short: Vec<&serde_json::Value> = report["stalls"].as_array().unwrap().iter().filter(|stall| stall["ms"].as_f64().unwrap() < 3.0).collect();
    assert!(short.is_empty(), "steps under 3 ms at a zero frame time counted as stalls: {short:?}");
    Ok(())
}

/// Pins the exit contract: a step on which the game asks to exit fails with the frame and
/// the exit code.
#[test]
fn a_step_fails_when_the_game_exits() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.step(2)?;
    bw.world_mut().write_message(AppExit::from_code(3));
    assert_eq!(bw.step(5).unwrap_err(), DriveError::AppExited { frame: 3, code: 3 });
    Ok(())
}

/// Pins `step_until`: it returns how many steps the condition took, checks before the
/// first step, and gives up after `max_frames` with an error naming them.
#[test]
fn step_until_counts_the_frames_a_condition_took() -> Result<(), DriveError> {
    use meadow::Screen;
    let mut bw = Driver::new(meadow_app())?;
    bw.step(3)?;
    assert_eq!(bw.step_until(10, |_| true)?, 0);
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    // Bevy applies a state change in the next frame's StateTransition schedule.
    assert_eq!(bw.step_until(10, |world| *world.resource::<State<Screen>>().get() == Screen::Playing)?, 1);
    let before = bw.frame();
    assert!(matches!(bw.step_until(10, |_| false).unwrap_err(), DriveError::NeverHeld { max_frames: 10, .. }));
    assert_eq!(bw.frame() - before, 10);
    Ok(())
}

/// The game's own screenshot, kept by its observer.
#[derive(Resource, Default)]
struct GameScreenshot(Option<Image>);

/// Pins exact shots: a shot taken after a step equals the frame that step rendered, as
/// the game's own screenshot of the primary window saw it, and taking it does not step.
/// The game's screenshot also shows that primary-window screenshots reach the game.
/// Before #80 a shot rendered the frame again once its pipelines had compiled, so it
/// differed from an incomplete frame the game had shot.
#[test]
fn a_shot_shows_the_frame_the_last_step_rendered() -> Result<(), DriveError> {
    use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
    let mut bw = Driver::new(meadow_app())?;
    bw.world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    bw.world_mut().init_resource::<GameScreenshot>();
    bw.step(20)?;
    bw.world_mut().spawn(Screenshot::primary_window()).observe(|captured: On<ScreenshotCaptured>, mut shot: ResMut<GameScreenshot>| shot.0 = Some(captured.image.clone()));
    bw.step(1)?;
    let frame = bw.frame();
    let shot = bw.shot()?;
    assert_eq!(bw.frame(), frame, "a shot must not step");
    // The game's readback reaches it through Bevy on a later step, still holding the
    // frame it was taken of.
    bw.step_until(5, |world| world.resource::<GameScreenshot>().0.is_some())?;
    let game = bw.world_mut().resource_mut::<GameScreenshot>().0.take().unwrap();
    let (game, shot) = (game.data.unwrap(), shot.data.unwrap());
    let differing = game.chunks(4).zip(shot.chunks(4)).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "{differing} pixels differ; game shot has {} zero bytes, driver shot {}", game.iter().filter(|b| **b == 0).count(), shot.iter().filter(|b| **b == 0).count());
    Ok(())
}

/// Pins #80's review: a frame the game takes a screenshot of draws into a texture Bevy
/// puts in place of the offscreen image, and Bevy copies it back only once its screenshot
/// shader is ready. Until then a shot that read the offscreen image showed the frame
/// before. The test takes that shader away, so the copy never happens, and the shot of
/// the frame the player moved in equals the game's screenshot of it, not the frame before.
#[test]
fn a_shot_of_a_frame_the_game_screenshot_shows_that_frame() -> Result<(), DriveError> {
    use bevy::{render::view::screenshot::{Screenshot, ScreenshotCaptured}, shader::Shader};
    let mut bw = Driver::new(meadow_app())?;
    bw.world_mut().init_resource::<GameScreenshot>();
    bw.step_until_drawn(10)?;
    let blit = bw.world().resource::<AssetServer>().get_path_id("embedded://bevy_render/view/window/screenshot.wesl").expect("Bevy loads its screenshot shader");
    bw.world_mut().resource_mut::<Assets<Shader>>().remove(blit.typed::<Shader>());
    bw.world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    bw.step(2)?;
    // The player moves in the screenshot's frame, so it differs from the frame before.
    let mut players = bw.world_mut().query_filtered::<&mut Transform, With<meadow::Player>>();
    players.single_mut(bw.world_mut()).unwrap().translation.x += 100.0;
    bw.world_mut().spawn(Screenshot::primary_window()).observe(|captured: On<ScreenshotCaptured>, mut shot: ResMut<GameScreenshot>| shot.0 = Some(captured.image.clone()));
    bw.step(1)?;
    // The screenshot shader is gone, so the frame lacks its pipeline, and the shot takes
    // it anyway.
    let shot = image::open(bw.save_shot("moved", ShotOptions::default().undrawn())?).unwrap().to_rgba8();
    bw.step_until(600, |world| {
        let arrived = world.resource::<GameScreenshot>().0.is_some();
        if !arrived { std::thread::sleep(Duration::from_millis(10)); }
        arrived
    })?;
    let game = bw.world_mut().resource_mut::<GameScreenshot>().0.take().unwrap();
    assert_eq!((game.width(), game.height()), shot.dimensions());
    let (game, shot) = (game.data.unwrap(), shot.into_raw());
    assert_eq!(game.len(), shot.len());
    let differing = game.chunks(4).zip(shot.chunks(4)).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "{differing} pixels differ");
    Ok(())
}

/// Puts an output attachment of the game's own in place of the offscreen image on every
/// frame, as Bevy's `ViewTargetAttachments` lets a game do: `usage`, 720 pixels tall, and
/// as wide as `widths` says, frame by frame in turn.
fn own_output_attachment(app: &mut App, usage: bevy::render::render_resource::TextureUsages, widths: &'static [u32]) {
    use bevy::render::{
        camera::ExtractedCamera,
        render_resource::{Extent3d, TextureDescriptor, TextureDimension, TextureFormat},
        renderer::RenderDevice,
        texture::OutputColorAttachment,
        view::{clear_view_attachments, prepare_view_attachments, ViewTargetAttachments},
        Render, RenderApp, RenderSystems,
    };
    let install = move |cameras: Query<&ExtractedCamera>, device: Res<RenderDevice>, mut attachments: ResMut<ViewTargetAttachments>, mut frame: Local<usize>| {
        let width = widths[*frame % widths.len()];
        *frame += 1;
        for target in cameras.iter().filter_map(|camera| camera.target.clone()) {
            let size = Extent3d { width, height: 720, depth_or_array_layers: 1 };
            let texture = device.create_texture(&TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format: TextureFormat::Rgba8UnormSrgb, usage, view_formats: &[] });
            attachments.insert(target, OutputColorAttachment::new(texture.create_view(&default()), TextureFormat::Rgba8UnormSrgb));
        }
    };
    app.sub_app_mut(RenderApp).add_systems(Render, install.in_set(RenderSystems::PrepareViews).after(clear_view_attachments).before(prepare_view_attachments));
}

/// Pins #80's review: a frame drawn into an output attachment the game made without
/// `COPY_SRC` cannot be read back, and the shot fails saying so. wgpu rejected the copy,
/// and the shot returned whatever the buffer held.
#[test]
fn a_shot_of_an_output_attachment_without_copy_src_fails() -> Result<(), DriveError> {
    use bevy::render::render_resource::TextureUsages;
    let mut app = meadow_app();
    own_output_attachment(&mut app, TextureUsages::RENDER_ATTACHMENT, &[1280]);
    let mut bw = Driver::new(app)?;
    bw.step(2)?;
    let error = bw.shot().unwrap_err().to_string();
    assert!(error.contains("without TextureUsages::COPY_SRC"), "{error}");
    Ok(())
}

/// Pins #80's review: a recording keeps one frame size, and a frame of another size, from
/// an output attachment the game put in place, fails its step instead of panicking.
#[test]
fn a_recording_frame_of_another_size_fails_its_step() -> Result<(), DriveError> {
    use bevy::render::render_resource::TextureUsages;
    let mut app = meadow_app();
    own_output_attachment(&mut app, TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC, &[1280, 1279]);
    let mut bw = Driver::new(app)?;
    bw.start_recording("sizes")?;
    bw.step(1)?;
    let error = bw.step(1).unwrap_err().to_string();
    assert!(error.contains("is 1279x720, and its first was 1280x720"), "{error}");
    Ok(())
}

/// The colour at window position `(x, y)` of `shot`.
fn pixel(shot: &Image, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * shot.width() + x) * 4) as usize;
    shot.data.as_ref().unwrap()[at..at + 4].try_into().unwrap()
}

fn near(color: [u8; 4], srgb: [f32; 3]) -> bool {
    color.iter().zip(srgb).all(|(&c, s)| (c as f32 - s * 255.0).abs() <= 2.0)
}

/// Pins #80: the second step's frame draws with every render pipeline it needs, so its
/// shot shows every sprite and the pond, which the game's own shader file draws. Driven
/// runs compile pipelines synchronously, and a step waits for the shader files the frame
/// before it lacked: the pond first needs its shader on the first step. Bevy compiled
/// them on a task pool and drew without them meanwhile, and driven frames come in
/// milliseconds, so Meadow's frames lacked pipelines past step 6, and a prototype lost
/// every sprite at frame 18 in 2 of 25 runs. The first frame lacks them, since Bevy's
/// own shaders reach the renderer only after it.
#[test]
fn the_second_frame_shows_every_sprite() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    bw.step(1)?;
    assert!(bw.step_until_drawn(0).is_err(), "the first frame drew before Bevy's shaders loaded");
    bw.step(1)?;
    assert_eq!(bw.step_until_drawn(0)?, 0, "the second frame lacked a pipeline");
    let shot = bw.shot()?;
    // A 1280 by 720 window centred on the meadow: world (x, y) shows at (640 + x, 360 - y).
    let at = |world: Vec2| ((640.0 + world.x) as u32, (360.0 - world.y) as u32);
    let (px, py) = at(Vec2::ZERO);
    assert!(near(pixel(&shot, px, py), [0.9, 0.5, 0.2]), "player missing: {:?}", pixel(&shot, px, py));
    for (name, bird) in meadow::BIRDS {
        let (x, y) = at(bird);
        assert!(near(pixel(&shot, x, y), [0.3, 0.5, 0.9]), "{name} missing: {:?}", pixel(&shot, x, y));
    }
    for seed in meadow::SEEDS {
        let (x, y) = at(seed);
        assert!(near(pixel(&shot, x, y), [0.95, 0.9, 0.3]), "seed at {seed} missing: {:?}", pixel(&shot, x, y));
    }
    let (x, y) = at(meadow::POND.center());
    let pond = meadow::POND_COLOR.to_srgba();
    assert!(near(pixel(&shot, x, y), [pond.red, pond.green, pond.blue]), "pond missing: {:?}", pixel(&shot, x, y));
    Ok(())
}

/// Pins #80: a shot reads the stepped frame back and runs no render, so render code that
/// assumes each render follows a game update, such as Bevy's light extraction (#76) or
/// its GPU readbacks, sees nothing of it. A counter in the render schedule stays put.
#[test]
fn a_shot_renders_nothing() -> Result<(), DriveError> {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
    let renders = Arc::new(AtomicUsize::new(0));
    let mut app = meadow_app();
    let counted = renders.clone();
    app.sub_app_mut(bevy::render::RenderApp).add_systems(bevy::render::Render, move || { counted.fetch_add(1, Ordering::SeqCst); });
    let mut bw = Driver::new(app)?;
    bw.step(3)?;
    assert_eq!(renders.load(Ordering::SeqCst), 3, "a step renders once");
    bw.shot()?;
    bw.save_shot("again", ShotOptions::default())?;
    assert_eq!(renders.load(Ordering::SeqCst), 3, "a shot rendered");
    Ok(())
}

/// Pins #80's error for a shot before the first step: nothing has rendered into the
/// offscreen image yet, and a shot no longer renders one itself. The first frame draws
/// before Bevy's own shaders have loaded, so a shot of it fails too, naming the pipelines
/// that still waited, unless it accepts an undrawn frame. Once a frame drew, shots work.
#[test]
fn a_shot_before_the_first_step_fails() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    let error = bw.shot().unwrap_err();
    assert_eq!(error, DriveError::NothingRendered);
    assert_eq!(error.to_string(), "no frame has rendered yet; step once before taking a shot");
    bw.step(1)?;
    let error = bw.shot().unwrap_err();
    assert!(matches!(error, DriveError::Undrawn { waiting, ref failed } if waiting > 0 && failed.is_empty()), "{error:?}");
    assert!(error.to_string().contains("which step_until_drawn waits for"), "{error}");
    bw.save_shot("first", ShotOptions::default().undrawn())?;
    bw.step_until_drawn(10)?;
    bw.shot()?;
    Ok(())
}

/// Pins the error for shots on an app without Bevy's renderer, such as a server.
#[test]
fn an_app_without_a_renderer_cannot_take_shots() -> Result<(), DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let mut bw = Driver::new(app)?;
    bw.step(3)?;
    assert_eq!(bw.shot().unwrap_err(), DriveError::NoRenderer);
    Ok(())
}

/// Pins where files go: `target/birdwatch/<test name>` by default, a second driver in the
/// same test beside it, and the builder's folder when one is given.
#[test]
fn saved_shots_land_in_the_test_s_folder() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.step(3)?;
    let path = bw.save_shot("menu", ShotOptions::default())?;
    assert_eq!(path.file_name().unwrap(), "menu.png");
    let folder = path.parent().unwrap();
    assert_eq!(folder.file_name().unwrap(), "saved_shots_land_in_the_test_s_folder");
    assert_eq!(folder.parent().unwrap().file_name().unwrap(), "birdwatch");
    // Cargo marks its target directory with this file.
    assert!(folder.parent().unwrap().parent().unwrap().join("CACHEDIR.TAG").exists());
    let png = image::open(&path).unwrap();
    assert_eq!((png.width(), png.height()), (1280, 720));

    let mut second = Driver::new(meadow_app())?;
    assert_eq!(second.out().file_name().unwrap(), "saved_shots_land_in_the_test_s_folder-2");
    second.step(1)?;

    let chosen = std::env::temp_dir().join(format!("birdwatch-out-{}", std::process::id()));
    let mut third = Driver::builder(meadow_app()).out(&chosen).build()?;
    third.step_until_drawn(10)?;
    assert_eq!(third.save_shot("x", ShotOptions::default())?, chosen.join("x.png"));
    // The driver writes its report into the folder when it drops.
    drop(third);
    std::fs::remove_dir_all(&chosen).ok();
    Ok(())
}

/// Pins #74: a saved shot cropped to a region and enlarged 3 times holds that region of
/// the frame, every pixel a 3 by 3 block, and the report lists the options. A region past
/// the shot fails and names both.
#[test]
fn a_saved_shot_crops_a_region_and_enlarges_it() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.step(3)?;
    bw.step_until_drawn(600)?;
    let whole = diff::image::open(bw.save_shot("whole", ShotOptions::default())?).unwrap().to_rgba8();
    let door = ShotOptions::default().crop(Crop::region(310, 495, 100, 170)).scale(3);
    let framed = diff::image::open(bw.save_shot("door", door)?).unwrap().to_rgba8();
    assert_eq!(framed.dimensions(), (300, 510));
    for (x, y, pixel) in framed.enumerate_pixels() {
        assert_eq!(pixel, whole.get_pixel(310 + x / 3, 495 + y / 3), "pixel {x},{y} is not its source pixel's block");
    }
    let past = bw.save_shot("past", ShotOptions::default().crop(Crop::region(1200, 0, 100, 100))).unwrap_err();
    assert_eq!(past.to_string(), "the crop 1200,0,100x100 reaches past the 1280x720 shot");
    let out = bw.out().to_path_buf();
    drop(bw);
    let calls = common::report(&out)["calls"].as_array().unwrap().iter().map(|c| c["call"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert!(calls.contains(&"save_shot(\"door\", crop 310,495,100x170, scale 3)".to_string()), "{calls:?}");
    Ok(())
}

/// Pins #74's comparison as a game's tests use it: two shots of one frame differ nowhere,
/// and a step that moves the player changes pixels inside one box.
#[test]
fn shots_compare_through_the_library() -> Result<(), DriveError> {
    let mut bw = common::playing()?;
    bw.step_until_drawn(600)?;
    let shoot = |bw: &mut Driver, name: &str| diff::image::open(bw.save_shot(name, ShotOptions::default()).unwrap()).unwrap().to_rgba8();
    let (before, again) = (shoot(&mut bw, "before"), shoot(&mut bw, "again"));
    assert!(!diff::compare(&before, &again, 0).unwrap().differs(), "two shots of one frame differ");
    bw.keyboard().hold(KeyCode::KeyD, 10)?;
    let after = shoot(&mut bw, "after");
    let found = diff::compare(&before, &after, 0).unwrap();
    let bounds = found.bounds.expect("the player walked, so pixels differ");
    assert!(found.count > 0 && u64::from(bounds.width) * u64::from(bounds.height) >= found.count);
    Ok(())
}

/// Two drivers in one test step independently.
#[test]
fn two_drivers_run_side_by_side() -> Result<(), DriveError> {
    let (mut a, mut b) = (Driver::new(meadow_app())?, Driver::new(meadow_app())?);
    a.world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    a.step(3)?;
    b.step(5)?;
    assert_eq!(*a.world().resource::<State<meadow::Screen>>().get(), meadow::Screen::Playing);
    assert_eq!(*b.world().resource::<State<meadow::Screen>>().get(), meadow::Screen::Menu);
    assert_ne!(a.shot()?.data, b.shot()?.data);
    Ok(())
}

/// This test binary again, running `args`, with its output. The child writes into a
/// target directory of its own, since it may run a test this process runs at the same
/// time, and two drivers of one test name would write the same files.
fn run_child(args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> std::process::Output {
    let target = std::env::temp_dir().join(format!("birdwatch-child-{}-{}", std::process::id(), args.join("-").replace(['/', ' '], "_")));
    std::fs::create_dir_all(&target).unwrap();
    // The folder test checks for the tag Cargo writes into a target directory.
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(args).env("CARGO_TARGET_DIR", &target);
    for (key, value) in env { child.env(key, value); }
    child.output().unwrap()
}

/// Pins #2's logger contract: only the first driven app in a process keeps Bevy's
/// `LogPlugin`, so a second one does not log that the global logger is already set. Bevy
/// writes that error to stderr, so the rest of this suite runs in a child process on
/// parallel threads, where the claim races.
#[test]
fn the_suite_logs_no_logger_error() {
    let output = run_child(&["--skip", "the_suite_logs_no_logger_error", "--skip", "watchdog", "--skip", "a_short_run_exits_cleanly"], &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the suite failed in the child:\n{}", String::from_utf8_lossy(&output.stdout));
    assert!(!stderr.contains("Could not set global logger"), "a logger error:\n{stderr}");
}

/// Pins that a wait that gives up names the line it was called on, so two waits in one
/// helper read apart, and that a helper marked `#[track_caller]` passes its caller's line
/// on. A failing test once printed only `NeverHeld { max_frames: 1200 }`.
#[test]
fn a_wait_that_gives_up_names_its_line() -> Result<(), DriveError> {
    fn two_waits(bw: &mut Driver) -> (DriveError, DriveError) {
        let first = bw.step_until(1, |_| false).unwrap_err();
        let second = bw.step_until(1, |_| false).unwrap_err();
        (first, second)
    }
    #[track_caller]
    fn waits_for_its_caller(bw: &mut Driver) -> DriveError {
        bw.step_until(1, |_| false).unwrap_err()
    }
    let mut bw = Driver::new(meadow_app())?;
    let line = |error: &DriveError| match error {
        DriveError::NeverHeld { caller, .. } => (caller.file().replace('\\', "/"), caller.line()),
        other => panic!("not NeverHeld: {other:?}"),
    };
    let (first, second) = two_waits(&mut bw);
    let (file, first_line) = line(&first);
    assert!(file.ends_with("tests/driver.rs"), "{first}");
    assert_eq!(line(&second).1, first_line + 1, "{second}");
    let here = line!() + 1;
    let called = waits_for_its_caller(&mut bw);
    assert_eq!(line(&called).1, here, "{called}");
    assert_eq!(first.to_string(), format!("the condition passed at {} did not hold within 1 frames", match &first { DriveError::NeverHeld { caller, .. } => caller.to_string(), _ => unreachable!() }));
    Ok(())
}

/// Pins the report: dropping the driver writes `report.json` whose first field is the
/// `summary`, which agents read first, naming the failed call and its error and the files
/// written. Every call follows with its frame, and every step with its wall time.
#[test]
fn dropping_the_driver_writes_its_report() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    let out = bw.out().to_path_buf();
    bw.step(3)?;
    let shot = bw.save_shot("menu", ShotOptions::default())?;
    assert!(bw.step_until(2, |_| false).is_err());
    drop(bw);

    let text = std::fs::read_to_string(out.join("report.json")).unwrap();
    // serde_json sorts keys when it parses, so the order shows only in the text.
    assert!(text.trim_start_matches(|c: char| c == '{' || c.is_whitespace()).starts_with("\"summary\""), "summary is not first:\n{text}");
    let report: serde_json::Value = serde_json::from_str(&text).unwrap();
    let summary = &report["summary"];
    assert_eq!(summary["result"], "error");
    assert_eq!(summary["frames"], 5);
    assert_eq!(summary["failed_call"]["call"], "step_until(2)");
    assert_eq!(summary["failed_call"]["frame"], 3);
    assert!(summary["failed_call"]["error"].as_str().unwrap().ends_with("did not hold within 2 frames"), "{summary}");
    // The failed `step_until` saved a failure shot (#29).
    assert_eq!(summary["files"], serde_json::json!([shot.display().to_string(), out.join("failure.png").display().to_string()]));
    let calls: Vec<(String, u64)> = report["calls"].as_array().unwrap().iter().map(|c| (c["call"].as_str().unwrap().to_string(), c["frame"].as_u64().unwrap())).collect();
    assert_eq!(calls, [("step(3)".to_string(), 0), ("save_shot(\"menu\")".to_string(), 3), ("step_until(2)".to_string(), 3)]);
    assert_eq!(report["step_ms"].as_array().unwrap().len(), 5);
    Ok(())
}

/// The child half of `the_watchdog_aborts_a_hung_step`. It does nothing unless that test
/// runs it: then a system blocks forever on the third frame, with a 2 s watchdog.
#[test]
fn watchdog_child() -> Result<(), DriveError> {
    let Some(out) = std::env::var_os("BIRDWATCH_WATCHDOG_OUT") else { return Ok(()) };
    let mut app = meadow_app();
    app.add_systems(Update, |mut frames: Local<u32>| {
        *frames += 1;
        if *frames == 3 { loop { std::thread::sleep(Duration::from_secs(1)); } }
    });
    let mut bw = Driver::builder(app).out(out).watchdog(Duration::from_secs(2)).build()?;
    bw.step(10)?;
    unreachable!("the third step never finishes");
}

/// Pins the watchdog: a step that never finishes cannot be recovered in the process, so
/// after the limit it writes the report, naming the hung call, and aborts.
#[test]
fn the_watchdog_aborts_a_hung_step() {
    let out = std::env::temp_dir().join(format!("birdwatch-watchdog-{}", std::process::id()));
    let started = std::time::Instant::now();
    let output = run_child(&["--exact", "watchdog_child", "--nocapture"], &[("BIRDWATCH_WATCHDOG_OUT", out.as_os_str())]);
    assert!(started.elapsed() < Duration::from_secs(30), "the watchdog took {:?}", started.elapsed());
    // `std::process::abort` raises SIGABRT, which is 6 on every Unix. On Windows it fails
    // fast, which ends the process with STATUS_STACK_BUFFER_OVERRUN.
    #[cfg(unix)]
    assert_eq!(std::os::unix::process::ExitStatusExt::signal(&output.status), Some(6), "not aborted: {:?}", output.status);
    #[cfg(windows)]
    assert_eq!(output.status.code(), Some(0xC000_0409_u32 as i32), "not aborted: {:?}", output.status);
    let report = common::report(&out);
    std::fs::remove_dir_all(&out).ok();
    assert_eq!(report["summary"]["result"], "watchdog");
    assert_eq!(report["summary"]["frames"], 2);
    assert_eq!(report["summary"]["failed_call"]["call"], "step(10)");
    assert_eq!(report["summary"]["failed_call"]["frame"], 0);
}

/// Pins clean teardown: a run that ends while Bevy still compiles render pipelines on its
/// task pool crashed the process on exit with NVIDIA's driver (a segfault after every
/// test had passed). It runs alone in a child process, since the crash comes at exit.
#[test]
fn a_short_run_exits_cleanly() {
    let output = run_child(&["--exact", "a_step_fails_when_the_game_exits"], &[]);
    assert!(output.status.success(), "the child ended with {:?}", output.status);
}

/// Pins #16: a driven run opens no audio device, as on a machine without speakers, so it
/// never reaches the speakers and never hangs in a sound server, as PipeWire's ALSA plugin
/// did in stripped environments. Nothing plays a sound, so its player gets no sink, while
/// sounds still exist as assets for the game to load.
#[test]
fn a_driven_run_opens_no_audio_device() -> Result<(), DriveError> {
    use bevy::audio::{AudioPlayer, AudioSink, AudioSource, GlobalVolume, Pitch};
    let mut bw = Driver::new(meadow_app())?;
    let pitch = bw.world_mut().resource_mut::<Assets<Pitch>>().add(Pitch::new(440.0, Duration::from_secs(1)));
    let player = bw.world_mut().spawn(AudioPlayer(pitch)).id();
    bw.step(3)?;
    assert!(bw.world().get::<AudioSink>(player).is_none(), "the sound played on a device");
    assert!(bw.world().contains_resource::<Assets<AudioSource>>(), "sounds cannot load");
    assert!(bw.world().contains_resource::<GlobalVolume>(), "game code that sets the volume would fail");
    Ok(())
}

/// A driver of an app without a renderer, which steps in well under a millisecond.
fn render_less(paced: bool) -> Result<Driver, DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let builder = Driver::builder(app);
    if paced { builder.paced() } else { builder }.build()
}

/// Pins #19's pacing: 30 paced steps of 1/60 s take at least the 0.5 s of game time they
/// advance, while the same steps unpaced finish far sooner.
#[test]
fn a_paced_driver_steps_no_faster_than_real_time() -> Result<(), DriveError> {
    let mut free = render_less(false)?;
    let started = std::time::Instant::now();
    free.step(30)?;
    // Far below the 500 ms the paced steps take, with room for a loaded machine.
    assert!(started.elapsed() < Duration::from_millis(400), "unpaced steps took {:?}", started.elapsed());
    let mut paced = render_less(true)?;
    let started = std::time::Instant::now();
    paced.step(30)?;
    assert!(started.elapsed() >= Duration::from_millis(490), "paced steps took {:?}", started.elapsed());
    assert_eq!(game_time(&paced), Duration::from_secs_f64(1.0 / 60.0) * 30);
    Ok(())
}

/// Pins #19's catch-up: wall time spent between steps counts, so steps after a pause run
/// unpaced until game time catches up, and the average stays at real time.
#[test]
fn a_paced_driver_catches_up_after_a_pause() -> Result<(), DriveError> {
    let mut paced = render_less(true)?;
    paced.step(1)?;
    std::thread::sleep(Duration::from_millis(300));
    let started = std::time::Instant::now();
    paced.step(12)?;
    // Below the 200 ms the 12 steps take paced, with room for a loaded machine.
    assert!(started.elapsed() < Duration::from_millis(150), "steps after a pause took {:?}", started.elapsed());
    Ok(())
}

/// Pins #28: the report sums up its step times, and lists each step that took three frame
/// times or longer as a stall. A game that sleeps 80 ms on its fourth frame stalls there.
#[test]
fn the_report_sums_up_step_times_and_stalls() -> Result<(), DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).add_systems(Update, |mut frame: Local<u32>| {
        *frame += 1;
        if *frame == 4 { std::thread::sleep(Duration::from_millis(80)); }
    });
    let mut bw = Driver::new(app)?;
    let out = bw.out().to_path_buf();
    bw.step(10)?;
    drop(bw);
    let report = common::report(&out);
    let stats = &report["summary"]["step_ms"];
    let stat = |key: &str| stats[key].as_f64().unwrap_or_else(|| panic!("no {key} in {stats}"));
    assert!(stat("max") >= stat("p99") && stat("p99") >= stat("p95") && stat("p95") >= stat("median"), "{stats}");
    assert!(stat("max") >= 80.0 && stat("mean") > 0.0, "{stats}");
    let stalls = report["stalls"].as_array().unwrap();
    assert!(stalls.iter().any(|stall| stall["frame"] == 4 && stall["ms"].as_f64().unwrap() >= 80.0), "no stall on frame 4: {stalls:?}");
    assert!(stalls.iter().all(|stall| stall["ms"].as_f64().unwrap() >= 50.0), "a stall under three frame times: {stalls:?}");
    Ok(())
}

/// Pins a review finding on #73: a stall is three of the frame time its own step used, also
/// after `set_frame_time` changed it. Steps of 13 ms are no stall at 1 s a frame and are
/// at 1 ms. The threshold came from the frame time at build, so 1 ms steps stalled only
/// from 3 s on.
#[test]
fn a_stall_counts_the_frame_time_of_its_step() -> Result<(), DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).add_systems(Update, || std::thread::sleep(Duration::from_millis(13)));
    let mut bw = Driver::builder(app).frame_time(Duration::from_secs(1)).build()?;
    let out = bw.out().to_path_buf();
    bw.step(2)?;
    bw.set_frame_time(Duration::from_millis(1));
    bw.step(2)?;
    drop(bw);
    let report = common::report(&out);
    let frames: Vec<u64> = report["stalls"].as_array().unwrap().iter().map(|stall| stall["frame"].as_u64().unwrap()).collect();
    assert_eq!(frames, [3, 4], "stalls: {}", report["stalls"]);
    Ok(())
}

/// Pins #51: a panic inside a call, here in a `step_until` condition, fails that call in
/// the report with the error `panicked` and reaches the test with its own payload. A test
/// that catches it can go on, and the report records the calls after it. The condition
/// panics before any step, so no game system is left half run.
#[test]
fn a_caught_panic_fails_its_call_and_later_calls_are_recorded() -> Result<(), DriveError> {
    let mut bw = render_less(false)?;
    let out = bw.out().to_path_buf();
    bw.step(1)?;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| bw.step_until(5, |_| panic!("the condition panicked on purpose"))));
    assert_eq!(unwound.unwrap_err().downcast_ref::<&str>(), Some(&"the condition panicked on purpose"));
    bw.step(1)?;
    bw.step(2)?;
    drop(bw);
    let report = common::report(&out);
    assert_eq!(report["summary"]["result"], "error");
    assert_eq!(report["summary"]["frames"], 4);
    assert_eq!(report["summary"]["failed_call"]["call"], "step_until(5)");
    assert_eq!(report["summary"]["failed_call"]["error"], "panicked");
    assert_eq!(common::calls(&report), ["step(1) at 0", "step_until(5) at 1: panicked", "step(1) at 1", "step(2) at 2"]);
    Ok(())
}

/// Pins #51 for a panic the test does not catch: the driver drops while it unwinds, the
/// report's result is `panicked`, and its failed call is the call the panic ended.
#[test]
fn an_uncaught_panic_names_the_call_it_ended() -> Result<(), DriveError> {
    let bw = render_less(false)?;
    let out = bw.out().to_path_buf();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut bw = bw;
        bw.step(2).unwrap();
        let _ = bw.step_until(5, |_| panic!("the condition panicked on purpose"));
    }));
    assert!(unwound.is_err(), "the condition did not panic");
    let report = common::report(&out);
    assert_eq!(report["summary"]["result"], "panicked");
    assert_eq!(report["summary"]["failed_call"]["call"], "step_until(5)");
    assert_eq!(report["summary"]["failed_call"]["frame"], 2);
    assert_eq!(report["summary"]["failed_call"]["error"], "panicked");
    assert_eq!(common::calls(&report), ["step(2) at 0", "step_until(5) at 2: panicked"]);
    Ok(())
}

/// Has the render world drop `ViewTargetAttachments` after the next frame renders, so the
/// shot of that frame panics inside its readback.
#[derive(Resource)]
struct BreakReadback;

/// Meadow, whose shots panic inside their readback once the test inserts [`BreakReadback`].
fn readback_breaking_app() -> App {
    use bevy::render::{view::ViewTargetAttachments, Extract, ExtractSchedule, Render, RenderApp, RenderSystems};
    let mut app = meadow_app();
    let render = app.sub_app_mut(RenderApp);
    render.add_systems(ExtractSchedule, |main: Extract<Option<Res<BreakReadback>>>, mut commands: Commands| {
        if main.is_some() { commands.insert_resource(BreakReadback); }
    });
    render.add_systems(Render, (|broken: Option<Res<BreakReadback>>, mut commands: Commands| {
        if broken.is_some() { commands.remove_resource::<ViewTargetAttachments>(); }
    }).in_set(RenderSystems::PostCleanup));
    app
}

/// The child half of `a_panic_inside_a_shot_reaches_the_test`. It does nothing unless that
/// test runs it, since a second panic while the first unwinds aborts the whole process.
#[test]
fn shot_panic_child() -> Result<(), DriveError> {
    let Some(out) = std::env::var_os("BIRDWATCH_SHOT_PANIC_OUT") else { return Ok(()) };
    let mut bw = Driver::builder(readback_breaking_app()).out(out).build()?;
    bw.step(3)?;
    bw.world_mut().insert_resource(BreakReadback);
    bw.step(1)?;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| bw.shot()));
    let payload = unwound.expect_err("the shot did not panic");
    let message = payload.downcast_ref::<String>().cloned().unwrap_or_default();
    // Bevy names the missing resource only with its `debug` feature.
    assert!(message.starts_with("Requested resource") && message.contains("does not exist"), "not the readback's panic: {message:?}");
    // The driver drops while this shot's panic unwinds, and shoots the frame again.
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || bw.shot().map(|_| ())));
    assert!(unwound.is_err(), "the second shot did not panic");
    Ok(())
}

/// Pins a panic inside a call's own readback (#51): the call only notes the failure as the
/// panic unwinds, so the test gets the readback's panic rather than an abort from a failure
/// shot that panicked again. A driver that drops during such a panic drops a failure shot
/// that panics too. It runs in a child process, since an abort would end this one.
#[test]
fn a_panic_inside_a_shot_reaches_the_test() {
    let out = std::env::temp_dir().join(format!("birdwatch-shot-panic-{}", std::process::id()));
    let output = run_child(&["--exact", "shot_panic_child", "--nocapture"], &[("BIRDWATCH_SHOT_PANIC_OUT", out.as_os_str())]);
    assert!(output.status.success(), "the child ended with {:?}:\n{}", output.status, String::from_utf8_lossy(&output.stderr));
    let report = common::report(&out);
    std::fs::remove_dir_all(&out).ok();
    assert_eq!(report["summary"]["result"], "panicked");
    assert_eq!(report["summary"]["failed_call"]["call"], "shot()");
    assert_eq!(report["summary"]["failed_call"]["error"], "panicked");
    assert_eq!(common::calls(&report), ["step(3) at 0", "world_mut() at 3", "step(1) at 3", "shot() at 4: panicked", "shot() at 4: panicked"]);
}

/// The RGBA pixels of the PNG at `path`.
fn png_pixels(path: &std::path::Path) -> Vec<u8> {
    image::open(path).unwrap_or_else(|e| panic!("cannot open {}: {e}", path.display())).to_rgba8().into_raw()
}

/// Pins #29: a failed call saves `failure.png`, the frame as it stood when the call
/// failed, and returns its own error unchanged.
#[test]
fn a_failed_call_saves_a_failure_shot() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    // A driver that never stepped has no frame to shoot.
    bw.step(3)?;
    bw.step_until_drawn(600)?;
    assert!(matches!(bw.step_until(2, |_| false).unwrap_err(), DriveError::NeverHeld { max_frames: 2, .. }));
    let failure = bw.out().join("failure.png");
    let shot = bw.shot()?;
    assert!(png_pixels(&failure) == *shot.data.as_ref().unwrap(), "failure.png is not the frame the call failed on");
    Ok(())
}

/// Pins #29 for panics: a driver dropped while its test panics, such as on a failed
/// assertion, saves `failure.png` too.
#[test]
fn a_panic_saves_a_failure_shot() {
    let out = std::sync::Arc::new(std::sync::Mutex::new(None));
    let seen = out.clone();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut bw = Driver::new(meadow_app()).unwrap();
        bw.step(3).unwrap();
        *seen.lock().unwrap() = Some(bw.out().to_path_buf());
        panic!("an assertion failed");
    }));
    assert!(panicked.is_err());
    let out = out.lock().unwrap().clone().unwrap();
    assert!(out.join("failure.png").exists(), "no failure shot in {}", out.display());
}

/// Pins a windowless app, such as a dedicated server built from `DefaultPlugins`: it
/// steps under `headless`, which has no window to render offscreen for, and a shot fails
/// for want of the window rather than of `headless`.
#[test]
fn a_windowless_app_steps_but_takes_no_shots() -> Result<(), DriveError> {
    let mut app = App::new();
    app.add_plugins(headless(DefaultPlugins.set(WindowPlugin { primary_window: None, exit_condition: bevy::window::ExitCondition::DontExit, ..default() }).build(), default()));
    let mut bw = Driver::new(app)?;
    bw.step(3)?;
    assert_eq!(bw.shot().unwrap_err(), DriveError::NoWindow);
    Ok(())
}

/// A camera that draws Meadow's window at `order`, seeing only a red sprite as large as
/// the window on render layer `layer`, so the cameras below it no longer show. A clear
/// colour would not hide them: cameras on one target share its texture, and only the
/// first of them clears it.
fn camera_over(world: &mut World, order: isize, layer: usize) -> Entity {
    use bevy::camera::visibility::RenderLayers;
    world.spawn((Sprite::from_color(Color::srgb(0.8, 0.1, 0.1), Vec2::new(1280.0, 720.0)), RenderLayers::layer(layer)));
    world.spawn((Camera2d, Camera { order, ..default() }, RenderLayers::layer(layer))).id()
}

/// The camera Bevy's UI draws `node` through.
fn ui_camera(bw: &Driver, node: Entity) -> Option<Entity> {
    bw.world().get::<bevy::ui::ComputedUiTargetCamera>(node)?.get()
}

/// Pins #65: Bevy's UI moves to a camera spawned with a higher order while the old camera
/// lives, as it would in a window, and the shot shows the menu over what that camera
/// draws. Birdwatch once marked the first camera it found for good, so the UI stayed
/// below the new camera, which covered it. A marker the game puts on the camera birdwatch
/// chose stays there when a camera of a still higher order comes.
#[test]
fn the_ui_follows_a_higher_order_camera() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.step_until_drawn(10)?;
    let over = camera_over(bw.world_mut(), 1, 1);
    bw.step(1)?;
    let path = bw.save_shot("menu-over-a-higher-camera", ShotOptions::default())?;
    let play = bw.find(Select::id("play"))?;
    // Just inside the button's left edge, clear of its label.
    let (centre, size) = (bw.world().get::<UiGlobalTransform>(play).unwrap().translation, bw.world().get::<ComputedNode>(play).unwrap().size());
    let shot = image::open(&path).unwrap().to_rgba8();
    let (x, y) = ((centre.x - size.x / 2.0 + 4.0) as u32, centre.y as u32);
    let color = shot.get_pixel(x, y).0;
    assert!(near(color, [0.25, 0.35, 0.25]), "the PLAY button is not drawn at ({x}, {y}): {color:?}");
    assert_eq!(ui_camera(&bw, play), Some(over));

    bw.world_mut().entity_mut(over).insert(bevy::ui::IsDefaultUiCamera);
    bw.step(1)?;
    let higher = camera_over(bw.world_mut(), 2, 2);
    bw.step(1)?;
    assert_eq!(ui_camera(&bw, play), Some(over), "the game's marker moved");
    assert!(bw.world().get::<bevy::ui::IsDefaultUiCamera>(higher).is_none());
    Ok(())
}

/// The camera a game system of [`meadow_marking`] puts Bevy's UI marker on, once, through
/// `Commands`, on the step after the test inserts it.
#[derive(Resource)]
struct MarkUiCamera(Entity);

/// Meadow with a `PostUpdate` system that marks the camera [`MarkUiCamera`] names, placed
/// in the schedule by `place`.
fn meadow_marking(place: impl FnOnce(bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem>) -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem>) -> Result<Driver, DriveError> {
    let mut app = meadow_app();
    let mark = |mut commands: Commands, mark: Option<Res<MarkUiCamera>>| {
        let Some(mark) = mark else { return };
        commands.entity(mark.0).insert(bevy::ui::IsDefaultUiCamera);
        commands.remove_resource::<MarkUiCamera>();
    };
    app.add_systems(PostUpdate, place(mark.into_configs()));
    Driver::new(app)
}

/// Pins #65's review: a game that marks a camera in `PostUpdate` keeps its marker even
/// when birdwatch moves its own marker to that camera in the same frame. Both inserts once
/// applied in one command flush with one change tick, so birdwatch took the game's marker
/// for its own and moved it to the next higher camera.
#[test]
fn a_game_marker_placed_with_birdwatchs_own_stays() -> Result<(), DriveError> {
    let mut bw = meadow_marking(|mark| mark.before(bevy::camera::CameraUpdateSystems))?;
    bw.step_until_drawn(10)?;
    let over = camera_over(bw.world_mut(), 1, 1);
    bw.world_mut().insert_resource(MarkUiCamera(over));
    bw.step(1)?;
    let play = bw.find(Select::id("play"))?;
    assert_eq!(ui_camera(&bw, play), Some(over));
    let higher = camera_over(bw.world_mut(), 2, 2);
    bw.step(1)?;
    assert_eq!(ui_camera(&bw, play), Some(over), "the game's marker moved");
    assert!(bw.world().get::<bevy::ui::IsDefaultUiCamera>(higher).is_none());
    Ok(())
}

/// Pins #65's review: a game that marks another camera after Bevy's camera update but
/// before the UI resolves its camera gets the UI on that camera in the same frame. Bevy
/// rejects two marked cameras, and under `headless` no camera is left on the window to
/// fall back to, so the UI had no camera for that frame while birdwatch's marker stayed.
#[test]
fn a_game_marker_placed_late_takes_the_ui_that_frame() -> Result<(), DriveError> {
    let mut bw = meadow_marking(|mark| mark.after(bevy::camera::CameraUpdateSystems).before(bevy::ui::UiSystems::Prepare))?;
    bw.step_until_drawn(10)?;
    let below = bw.world_mut().spawn((Camera2d, Camera { order: -1, ..default() })).id();
    bw.step(1)?;
    bw.world_mut().insert_resource(MarkUiCamera(below));
    bw.step(1)?;
    let play = bw.find(Select::id("play"))?;
    assert_eq!(ui_camera(&bw, play), Some(below));
    Ok(())
}

/// Pins the pixel and region readings: a pixel of the pond reads its colour, a region
/// inside it measures that colour with no spread, a region across its edge spreads, and
/// a pixel or crop past the shot fails. The pond's colour comes from the game's own
/// shader, so the frame must have drawn.
#[test]
fn pixels_and_regions_read_the_pond_s_colour() -> Result<(), DriveError> {
    let mut bw = common::playing()?;
    bw.step_until_drawn(10)?;
    // A 1280 by 720 window centred on the meadow: world (x, y) shows at (640 + x, 360 - y).
    let centre = meadow::POND.center();
    let (x, y) = ((640.0 + centre.x) as u32, (360.0 - centre.y) as u32);
    let pond = meadow::POND_COLOR.to_srgba().to_u8_array();
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 2);
    assert!(near(bw.pixel(x, y)?, pond), "{:?} is not the pond's {pond:?}", bw.pixel(x, y)?);
    let inside = bw.measure(ShotOptions::default().crop(Crop::region(x - 40, y - 20, 80, 40)))?;
    assert_eq!((inside.pixels, inside.spread), (3200, [0.0; 4]));
    let enlarged = bw.measure(ShotOptions::default().crop(Crop::region(x - 40, y - 20, 80, 40)).scale(4))?;
    assert_eq!(enlarged.pixels, 3200, "the scale changed what was measured");
    assert!(near(inside.mean.map(|v| v.round() as u8), pond), "{inside:?}");
    let across = bw.measure(ShotOptions::default().crop(Crop::region(x - 100, y - 20, 80, 40)))?;
    assert!(across.spread[1] > 10.0, "a region across the pond's edge does not spread: {across:?}");
    assert!(matches!(bw.pixel(1280, 0), Err(DriveError::BadCrop { .. })));
    assert!(matches!(bw.measure(ShotOptions::default().crop(Crop::region(1200, 0, 100, 10))), Err(DriveError::BadCrop { .. })));
    Ok(())
}

/// Pins the UI marker against a game that answers birdwatch's own marker, as #77's review
/// found for the shadow LOD marker: an observer that marks the game's camera whenever
/// another camera gets `IsDefaultUiCamera` runs inside birdwatch's insert, and its marker
/// wins. A flag that hid every insert during birdwatch's own left both cameras marked,
/// which Bevy rejects, so the UI lost its camera.
#[test]
fn a_game_ui_marker_placed_in_answer_to_birdwatch_s_wins() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.step_until_drawn(10)?;
    let below = bw.world_mut().spawn((Camera2d, Camera { order: -1, ..default() })).id();
    bw.step(1)?;
    bw.world_mut().add_observer(move |insert: On<Insert<bevy::ui::IsDefaultUiCamera>>, mut commands: Commands| {
        if insert.entity != below { commands.entity(below).insert(bevy::ui::IsDefaultUiCamera); }
    });
    // Birdwatch moves its marker to the higher camera as it appears. The step it does
    // so on is the one that counts: a marker left there is gone a frame later.
    let over = camera_over(bw.world_mut(), 1, 1);
    bw.step(1)?;
    let play = bw.find(Select::id("play"))?;
    assert_eq!(ui_camera(&bw, play), Some(below), "the game's marker did not take the UI");
    assert!(!bw.world().entity(over).contains::<bevy::ui::IsDefaultUiCamera>(), "birdwatch's marker stayed on the higher camera");
    Ok(())
}
