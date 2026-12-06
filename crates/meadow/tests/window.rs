//! The window a driven run emulates, its size (#97) and its screen's scale factor (#98),
//! exercised on Meadow through the driver and through `birdwatch start --window`.

#[path = "common/cli.rs"]
mod cli;

use bevy::{prelude::*, window::PrimaryWindow};
use bevy_birdwatch::{headless, DriveError, Driver, DriverBuilder, Select, ShotOptions};
use birdwatch::OK;
use cli::{birdwatch, sessions};
use image::RgbaImage;
use meadow::{Score, Screen};

/// A builder for Meadow, built as a game builds its app for a driven run.
fn meadow() -> DriverBuilder {
    Driver::builder(meadow::app(headless(DefaultPlugins.build(), default())))
}

/// The primary window as the game reads it.
fn window(bw: &mut Driver) -> Window {
    let world = bw.world_mut();
    world.query_filtered::<&Window, With<PrimaryWindow>>().single(world).unwrap().clone()
}

/// A shot of the first frame that drew everything it queued.
fn drawn_shot(bw: &mut Driver, name: &str) -> Result<RgbaImage, DriveError> {
    bw.step(1)?.step_until_drawn(60)?;
    Ok(image::open(bw.save_shot(name, ShotOptions::default())?).unwrap().to_rgba8())
}

/// Meadow's button colour, `srgb(0.25, 0.35, 0.25)`, as a shot's 8-bit sRGB holds it.
const BUTTON: [u8; 3] = [64, 89, 64];

/// Meadow's bird colour before it is spotted, `srgb(0.3, 0.5, 0.9)`.
const BIRD: [u8; 3] = [77, 128, 230];

/// The box, `[x, y, width, height]` in pixels of `shot`, of the first block of `colour`
/// from the top: the rows from the first row that holds the colour down to the first row
/// after it that does not, and the colour's run on that first row. Meadow's UI nodes and
/// sprites are axis-aligned rectangles, so this is the topmost one of that colour.
fn first_block(shot: &RgbaImage, colour: [u8; 3]) -> Option<[u32; 4]> {
    let is = |x: u32, y: u32| shot.get_pixel(x, y).0[..3].iter().zip(colour).all(|(&a, b)| a.abs_diff(b) <= 2);
    let top = (0..shot.height()).find(|&y| (0..shot.width()).any(|x| is(x, y)))?;
    let left = (0..shot.width()).find(|&x| is(x, top))?;
    let width = (left..shot.width()).take_while(|&x| is(x, top)).count() as u32;
    let height = (top..shot.height()).take_while(|&y| is(left, y)).count() as u32;
    Some([left, top, width, height])
}

/// The centre of `block`, in pixels of the shot it came from.
fn centre([x, y, width, height]: [u32; 4]) -> Vec2 {
    Vec2::new(x as f32 + width as f32 / 2.0, y as f32 + height as f32 / 2.0)
}

/// Pins #97: a driver built with a window size takes shots of that size, and the game's
/// `Window` reads it.
#[test]
fn a_window_size_sets_the_shot_and_the_game_s_window() -> Result<(), DriveError> {
    let mut bw = meadow().window(800, 600).build()?;
    let shot = drawn_shot(&mut bw, "menu")?;
    assert_eq!(shot.dimensions(), (800, 600));
    let window = window(&mut bw);
    assert_eq!((window.width(), window.height(), window.physical_width(), window.physical_height()), (800.0, 600.0, 800, 600));
    Ok(())
}

/// Pins #97's default: without a window size the game's own holds, Bevy's 1280 by 720
/// for Meadow, which sets none.
#[test]
fn without_a_window_size_the_game_s_own_holds() -> Result<(), DriveError> {
    let mut bw = meadow().build()?;
    assert_eq!(drawn_shot(&mut bw, "menu")?.dimensions(), (1280, 720));
    assert_eq!(window(&mut bw).scale_factor(), 1.0);
    Ok(())
}

/// Pins #98's first criterion: at scale factor 2 a 640 by 360 window gives 1280 by 720
/// shots, and Meadow's buttons, 220 by 56 logical pixels, span 440 by 112 shot pixels.
#[test]
fn a_scale_factor_lays_the_ui_out_as_on_that_screen() -> Result<(), DriveError> {
    let mut bw = meadow().window(640, 360).scale_factor(2.0).build()?;
    let shot = drawn_shot(&mut bw, "menu")?;
    assert_eq!(shot.dimensions(), (1280, 720));
    let play = first_block(&shot, BUTTON).expect("a button in the shot");
    assert_eq!(play[2..], [440, 112]);
    let window = window(&mut bw);
    assert_eq!((window.width(), window.height(), window.scale_factor()), (640.0, 360.0, 2.0));
    Ok(())
}

/// Pins that a scale factor alone keeps the game's logical size: Meadow's 1280 by 720
/// window on a screen of factor 2 shoots at 2560 by 1440.
#[test]
fn a_scale_factor_alone_keeps_the_game_s_logical_size() -> Result<(), DriveError> {
    let mut bw = meadow().scale_factor(2.0).build()?;
    bw.step(1)?;
    let window = window(&mut bw);
    assert_eq!((window.width(), window.physical_width()), (1280.0, 2560));
    Ok(())
}

/// Pins #98's second criterion for the UI: at factors 1 and 2, a click on PLAY by its
/// test id and a click at PLAY's centre as read off a shot both press it.
#[test]
fn ui_clicks_land_at_scale_factors_1_and_2() -> Result<(), DriveError> {
    for factor in [1.0, 2.0] {
        let mut bw = meadow().window(640, 360).scale_factor(factor).build()?;
        bw.step(2)?.click(Select::id("play"))?.step(1)?;
        assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing, "a click on id:play at factor {factor}");

        let mut bw = meadow().window(640, 360).scale_factor(factor).build()?;
        let shot = drawn_shot(&mut bw, "menu")?;
        let play = first_block(&shot, BUTTON).expect("a button in the shot");
        bw.click(centre(play))?.step(1)?;
        assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing, "a click at {play:?} read off the shot at factor {factor}");
    }
    Ok(())
}

/// Pins #98's second criterion for the world: at factors 1 and 2, a click on Robin by
/// name and a click at Robin as read off a shot both spot it. An 800 by 600 window
/// shows Robin, at world (-300, 180), at (100, 120) logical pixels.
#[test]
fn world_clicks_land_at_scale_factors_1_and_2() -> Result<(), DriveError> {
    let playing = |factor: f32| -> Result<Driver, DriveError> {
        let mut bw = meadow().window(800, 600).scale_factor(factor).build()?;
        bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
        bw.step(2)?;
        Ok(bw)
    };
    for factor in [1.0, 2.0] {
        let mut bw = playing(factor)?;
        bw.click(Select::name("Robin"))?;
        assert_eq!(bw.world().resource::<Score>().birds, 1, "a click on name:Robin at factor {factor}");

        let mut bw = playing(factor)?;
        let shot = drawn_shot(&mut bw, "round")?;
        let robin = first_block(&shot, BIRD).expect("a bird in the shot");
        assert_eq!(centre(robin), Vec2::new(100.0, 120.0) * factor, "Robin's centre in the shot at factor {factor}");
        bw.click(centre(robin))?;
        assert_eq!(bw.world().resource::<Score>().birds, 1, "a click at {robin:?} read off the shot at factor {factor}");
    }
    Ok(())
}

/// Pins that pointer positions are shot pixels, which are physical: at factor 2, pointing
/// at (200, 150) puts the game's cursor at (100, 75) logical pixels.
#[test]
fn the_cursor_takes_shot_pixels_as_physical() -> Result<(), DriveError> {
    let mut bw = meadow().window(640, 360).scale_factor(2.0).build()?;
    bw.step(1)?.point_at(Vec2::new(200.0, 150.0))?;
    let window = window(&mut bw);
    assert_eq!((window.cursor_position(), window.physical_cursor_position()), (Some(Vec2::new(100.0, 75.0)), Some(Vec2::new(200.0, 150.0))));
    Ok(())
}

/// Pins the builder's checks: a window of no pixels and a scale factor not above 0 fail
/// the build, saying why.
#[test]
fn a_window_without_pixels_fails_the_build() {
    let Err(error) = meadow().window(0, 600).build() else { panic!("a window 0 pixels wide built") };
    assert!(matches!(&error, DriveError::BadWindow(why) if why.contains("0x600")), "{error}");
    let Err(error) = meadow().scale_factor(0.0).build() else { panic!("a scale factor of 0 built") };
    assert!(matches!(&error, DriveError::BadWindow(why) if why.contains("scale factor 0")), "{error}");
}

/// Pins #97 and #98 on the command line: `start --window 800x600` serves 800 by 600
/// shots, and with `@2` the `ui` rects are shot pixels, so PLAY's rect is twice its
/// logical size and a click at its centre, as read off `ui`, presses it.
#[test]
fn start_takes_a_window_size_and_scale_factor() {
    let sessions = sessions("window");
    let (code, out) = birdwatch(&sessions, &["start", "--window", "800x600", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    birdwatch(&sessions, &["step", "3"]);
    let (code, out) = birdwatch(&sessions, &["shot", "menu", "--undrawn"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(image::image_dimensions(sessions.join("default").join("menu.png")).unwrap(), (800, 600));
    assert_eq!(birdwatch(&sessions, &["stop"]).0, OK);

    let (code, out) = birdwatch(&sessions, &["start", "--window", "640x360@2", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    birdwatch(&sessions, &["step", "3"]);
    let (code, out) = birdwatch(&sessions, &["shot", "menu", "--undrawn"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(image::image_dimensions(sessions.join("default").join("menu.png")).unwrap(), (1280, 720));
    let (code, out) = birdwatch(&sessions, &["--json", "ui"]);
    assert_eq!(code, OK, "{out}");
    let response: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let play = response["ui"].as_array().unwrap().iter().find(|node| node["id"] == "play").expect("PLAY in the outline");
    let rect: Vec<f32> = play["rect"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
    assert_eq!(rect[2..], [440.0, 112.0], "{out}");
    let (code, out) = birdwatch(&sessions, &["click", &format!("{},{}", rect[0], rect[1])]);
    assert_eq!(code, OK, "{out}");
    let (code, out) = birdwatch(&sessions, &["wait", "screen=Playing", "--max", "5"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(birdwatch(&sessions, &["stop"]).0, OK);
}

/// Pins a malformed `--window`: the command line refuses it before starting a game.
#[test]
fn start_refuses_a_malformed_window() {
    let sessions = sessions("bad-window");
    let (code, out) = birdwatch(&sessions, &["start", "--window", "800", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_ne!(code, OK, "{out}");
    assert!(out.contains("WIDTHxHEIGHT"), "{out}");
    assert!(!sessions.join("default").join("app.log").exists(), "a game started");
}

/// Pins `run --window`: a script's started game emulates the window as `start` would.
#[test]
fn run_starts_its_game_in_the_window() {
    let sessions = sessions("run-window");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("shot.bw");
    std::fs::write(&script, "step 3\nshot menu --undrawn\n").unwrap();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--window", "320x200@1.5", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(image::image_dimensions(sessions.join("default").join("menu.png")).unwrap(), (480, 300));
}

/// Pins touch at a scale factor (#98 with #99): at factors 1 and 2, a tap on PLAY by its
/// test id and a tap at PLAY's centre as read off a shot both press it, and Bevy's
/// `Touches` holds the finger in logical pixels, as a touch screen reports it.
#[test]
fn taps_land_at_scale_factors_1_and_2() -> Result<(), DriveError> {
    use bevy::input::touch::Touches;
    for factor in [1.0, 2.0] {
        let mut bw = meadow().window(640, 360).scale_factor(factor).build()?;
        bw.step(2)?.tap(Select::id("play"))?.step(1)?;
        assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing, "a tap on id:play at factor {factor}");

        let mut bw = meadow().window(640, 360).scale_factor(factor).build()?;
        let shot = drawn_shot(&mut bw, "menu-tap")?;
        let play = first_block(&shot, BUTTON).expect("a button in the shot");
        let at = centre(play);
        bw.touch(0).down(at)?.step(1)?;
        let held = bw.world().resource::<Touches>().get_pressed(0).map(|touch| touch.position()).expect("the finger is down");
        assert!((held - at / factor).length() < 0.01, "Touches holds {held} for a finger at {at} in shot pixels at factor {factor}");
        bw.touch(0).up()?.step(2)?;
        assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing, "a tap at {play:?} read off the shot at factor {factor}");
    }
    Ok(())
}

/// Steps Meadow once, which spawns its camera, and gives the camera a viewport from shot
/// pixel `origin` of `size` shot pixels.
fn with_viewport(bw: &mut Driver, origin: UVec2, size: UVec2) -> Result<(), DriveError> {
    use bevy::camera::Viewport;
    bw.step(1)?;
    let world = bw.world_mut();
    let mut camera = world.query::<&mut Camera>().single_mut(world).unwrap();
    camera.viewport = Some(Viewport { physical_position: origin, physical_size: size, ..default() });
    Ok(())
}

/// Pins positions under a camera viewport at factor 2: Bevy lays UI out from the UI
/// camera's viewport origin and picks UI there (bevy_ui 0.20, `picking_backend.rs`), so a
/// tap and a click on PLAY by its test id press it with the viewport at shot pixel
/// (200, 150).
#[test]
fn ui_selectors_land_under_a_viewport() -> Result<(), DriveError> {
    let menu = || -> Result<Driver, DriveError> {
        let mut bw = meadow().window(640, 360).scale_factor(2.0).build()?;
        with_viewport(&mut bw, UVec2::new(200, 150), UVec2::new(1000, 560))?;
        bw.step(2)?;
        Ok(bw)
    };
    let mut bw = menu()?;
    bw.tap(Select::id("play"))?.step(1)?;
    assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing, "a tap on id:play under the viewport");
    let mut bw = menu()?;
    bw.click(Select::id("play"))?.step(1)?;
    assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing, "a click on id:play under the viewport");
    Ok(())
}

/// Pins world positions under a camera viewport at factor 2: a click on Robin by name
/// spots it with the viewport at shot pixel (200, 150).
#[test]
fn world_selectors_land_under_a_viewport() -> Result<(), DriveError> {
    let mut bw = meadow().window(800, 600).scale_factor(2.0).build()?;
    with_viewport(&mut bw, UVec2::new(200, 150), UVec2::new(1400, 1050))?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(2)?;
    bw.click(Select::name("Robin"))?;
    assert_eq!(bw.world().resource::<Score>().birds, 1);
    Ok(())
}

/// Pins input against a scale factor the game changes after the build: the offscreen
/// image keeps the factor it was made with, 2, which cameras render and picking locates
/// at, so `CursorMoved` and `Touches` take shot pixels at that factor too, though the
/// game's `scale_factor_override` of 3 in `Startup` changed its `Window`. The window holds
/// its cursor in physical pixels, which a shot's pixels are, and reads it back in logical
/// pixels at its own factor, as Bevy's `Window` does.
#[test]
fn input_keeps_the_image_s_scale_factor_after_a_game_override() -> Result<(), DriveError> {
    use bevy::{input::touch::Touches, window::CursorMoved};
    #[derive(Resource, Default)]
    struct Moved(Vec<Vec2>);
    let mut app = meadow::app(headless(DefaultPlugins.build(), default()));
    app.init_resource::<Moved>()
        .add_systems(Startup, |mut window: Single<&mut Window, With<PrimaryWindow>>| window.resolution.set_scale_factor_override(Some(3.0)))
        .add_systems(PreUpdate, |mut moves: MessageReader<CursorMoved>, mut moved: ResMut<Moved>| moved.0.extend(moves.read().map(|m| m.position)));
    let mut bw = Driver::builder(app).window(640, 360).scale_factor(2.0).build()?;
    bw.step(1)?;
    assert_eq!(window(&mut bw).scale_factor(), 3.0, "the game's override applies to its window");
    bw.point_at(Vec2::new(200.0, 150.0))?;
    assert_eq!(bw.world().resource::<Moved>().0, [Vec2::new(100.0, 75.0)], "CursorMoved");
    assert_eq!(window(&mut bw).physical_cursor_position(), Some(Vec2::new(200.0, 150.0)), "the window's physical cursor");
    assert_eq!(window(&mut bw).cursor_position(), Some(Vec2::new(200.0, 150.0) / 3.0), "the window's cursor");
    bw.touch(0).down(Vec2::new(200.0, 150.0))?.step(1)?;
    assert_eq!(bw.world().resource::<Touches>().get_pressed(0).map(|touch| touch.position()), Some(Vec2::new(100.0, 75.0)), "Touches");
    Ok(())
}

/// Pins a window past the GPU's largest texture side, 16384 pixels on lavapipe: the build
/// fails with `BadWindow`, naming the physical size, where making the offscreen image
/// overflowed Bevy's pixel count and panicked. The physical size counts, so 10000 logical
/// pixels at factor 2 fail too.
#[test]
fn a_window_past_the_gpu_s_limit_fails_the_build() {
    let Err(error) = meadow().window(65536, 65536).build() else { panic!("a window of 65536x65536 built") };
    assert!(matches!(&error, DriveError::BadWindow(why) if why.contains("65536x65536")), "{error}");
    let Err(error) = meadow().window(10000, 100).scale_factor(2.0).build() else { panic!("a window of 20000x200 physical pixels built") };
    assert!(matches!(&error, DriveError::BadWindow(why) if why.contains("20000x200")), "{error}");
}

/// Pins a served game given a window past the GPU's limit in `BIRDWATCH_WINDOW`: it exits
/// with code 2 and says why, rather than panicking with code 101.
#[test]
fn a_served_game_refuses_a_window_past_the_gpu_s_limit() {
    let sessions = sessions("huge-window");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_meadow"))
        .env(birdwatch_protocol::SESSION_DIR_VAR, sessions.join("default"))
        .env(birdwatch_protocol::WINDOW_VAR, "65536x65536")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("65536x65536"), "{stderr}");
}

/// Pins `start --window` past 16384 pixels on a side: the command line refuses it before
/// starting a game, counting the physical size.
#[test]
fn start_refuses_a_window_past_16384_pixels() {
    let sessions = sessions("too-big-window");
    for window in ["16385x600", "10000x600@2"] {
        let (code, out) = birdwatch(&sessions, &["start", "--window", window, "--", env!("CARGO_BIN_EXE_meadow")]);
        assert_ne!(code, OK, "{window}: {out}");
        assert!(out.contains("16384"), "{window}: {out}");
        assert!(!sessions.join("default").join("app.log").exists(), "a game started for {window}");
    }
}

/// Pins the window's cursor at the far corner of a 640x480 shot after the game raised its
/// scale factor override from 2 to 3 after the build. Kept as a logical position at the
/// image's factor, 2, the cursor became (957, 717) physical pixels at the window's 3, past
/// its 640x480, and both of the window's cursor accessors returned `None`.
#[test]
fn the_window_s_cursor_stays_inside_after_the_override_rises() -> Result<(), DriveError> {
    let mut bw = meadow().window(320, 240).scale_factor(2.0).build()?;
    bw.step(1)?;
    {
        let world = bw.world_mut();
        let mut window = world.query_filtered::<&mut Window, With<PrimaryWindow>>().single_mut(world).unwrap();
        window.resolution.set_scale_factor_override(Some(3.0));
    }
    bw.step(1)?;
    assert_eq!(window(&mut bw).scale_factor(), 3.0, "the game's override applies to its window");
    bw.point_at(Vec2::new(638.0, 478.0))?;
    let window = window(&mut bw);
    assert_eq!(window.physical_cursor_position(), Some(Vec2::new(638.0, 478.0)), "the window's physical cursor");
    assert_eq!(window.cursor_position(), Some(Vec2::new(638.0, 478.0) / 3.0), "the window's cursor");
    Ok(())
}
