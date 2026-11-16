//! The driver core, exercised on Meadow through the public API only.

use std::time::Duration;

use bevy::prelude::*;
use bevy_birdwatch::{diff, headless, Crop, DriveError, Driver, ShotOptions};

mod common;

fn meadow_app() -> App {
    meadow::app(headless(DefaultPlugins.build()))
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
    assert_eq!(bw.step_until(10, |_| false).unwrap_err(), DriveError::NeverHeld { max_frames: 10 });
    assert_eq!(bw.frame() - before, 10);
    Ok(())
}

/// The game's own screenshot, kept by its observer.
#[derive(Resource, Default)]
struct GameScreenshot(Option<Image>);

/// Pins exact shots: a shot taken after a step equals the frame that step rendered, as
/// the game's own screenshot of the primary window saw it, and taking it does not step.
/// The game's screenshot also shows that primary-window screenshots reach the game.
#[test]
fn a_shot_shows_the_frame_the_last_step_rendered() -> Result<(), DriveError> {
    use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
    let mut bw = Driver::new(meadow_app())?;
    bw.world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    bw.world_mut().init_resource::<GameScreenshot>();
    bw.step(20)?;
    // A frame rendered while a pipeline it needs still compiles is incomplete, and the
    // driver's shot, which waits for them, would differ from it. Under parallel tests the
    // final blit compiled after frame 21 in about one run in six. This shot settles them.
    bw.shot()?;
    bw.world_mut().spawn(Screenshot::primary_window()).observe(|captured: On<ScreenshotCaptured>, mut shot: ResMut<GameScreenshot>| shot.0 = Some(captured.image.clone()));
    bw.step(1)?;
    let frame = bw.frame();
    let shot = bw.shot()?;
    assert_eq!(bw.frame(), frame, "a shot must not step");
    // The game's readback may come back after the driver's, and then reaches the game on
    // the next step, still holding the frame it was taken of.
    bw.step_until(5, |world| world.resource::<GameScreenshot>().0.is_some())?;
    let game = bw.world_mut().resource_mut::<GameScreenshot>().0.take().unwrap();
    let (game, shot) = (game.data.unwrap(), shot.data.unwrap());
    let differing = game.chunks(4).zip(shot.chunks(4)).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "{differing} pixels differ; game shot has {} zero bytes, driver shot {}", game.iter().filter(|b| **b == 0).count(), shot.iter().filter(|b| **b == 0).count());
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

/// Pins settling: Bevy compiles render pipelines on a task pool and draws without them
/// meanwhile, and driven frames come in milliseconds, so a shot must wait for them. The
/// prototype lost every sprite at frame 18 in 2 of 25 runs without it. The first shot
/// once `step_until_drawn` returns shows every sprite. On Metal the clear colour drew
/// before the sprite shaders loaded, so a frame with any pixel drawn did not mean the
/// shaders had.
#[test]
fn the_first_drawn_shot_shows_every_sprite() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow_app())?;
    bw.world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    bw.step(1)?;
    bw.step_until_drawn(600)?;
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
    third.step(1)?;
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
    assert_eq!(summary["failed_call"]["error"], DriveError::NeverHeld { max_frames: 2 }.to_string());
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
    assert_eq!(bw.step_until(2, |_| false).unwrap_err(), DriveError::NeverHeld { max_frames: 2 });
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
    app.add_plugins(headless(DefaultPlugins.set(WindowPlugin { primary_window: None, exit_condition: bevy::window::ExitCondition::DontExit, ..default() }).build()));
    let mut bw = Driver::new(app)?;
    bw.step(3)?;
    assert_eq!(bw.shot().unwrap_err(), DriveError::NoWindow);
    Ok(())
}
