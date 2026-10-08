//! Keyboard and gamepad input, exercised on Meadow through the public API only.

use bevy::{input::gamepad::GamepadAxis, prelude::*};
use bevy_birdwatch::{headless, DriveError, Driver, Select};
use meadow::{Player, Screen, SPEED};

fn meadow() -> Result<Driver, DriveError> {
    Driver::new(meadow::app(headless(DefaultPlugins.build())))
}

fn playing() -> Result<Driver, DriveError> {
    let mut bw = meadow()?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(2)?;
    Ok(bw)
}

fn player_x(bw: &mut Driver) -> f32 {
    let world = bw.world_mut();
    world.query_filtered::<&Transform, With<Player>>().single(world).unwrap().translation.x
}

/// Pins held keys: 30 steps of D at a 1/60 s frame time move Meadow's player right by
/// exactly half its speed per second, and the hold takes exactly those steps.
#[test]
fn holding_a_key_moves_the_player() -> Result<(), DriveError> {
    let mut bw = playing()?;
    let before = bw.frame();
    bw.hold(KeyCode::KeyD, 30)?;
    assert_eq!(bw.frame() - before, 30);
    assert_eq!(player_x(&mut bw), SPEED / 2.0);
    // The release reaches the game on the next step, and the player stops.
    bw.step(5)?;
    assert_eq!(player_x(&mut bw), SPEED / 2.0);
    Ok(())
}

/// Pins key presses as Bevy input: Escape during a round returns to the menu.
#[test]
fn escape_returns_to_the_menu() -> Result<(), DriveError> {
    let mut bw = playing()?;
    bw.press(KeyCode::Escape)?.step(1)?.release(KeyCode::Escape)?.step(1)?;
    assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Menu);
    Ok(())
}

/// Pins typing: each character arrives with its text, the space included, so a focused
/// text field fills.
#[test]
fn typing_fills_a_focused_text_field() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.click(Select::id("journal"))?.step(2)?;
    bw.click(Select::id("journal-name"))?.step(1)?;
    let before = bw.frame();
    bw.type_text("Wren 2")?;
    assert_eq!(bw.frame() - before, 6, "one step per character");
    bw.step(1)?;
    let field = bw.find(Select::id("journal-name"))?;
    assert_eq!(bw.world().get::<bevy::text::EditableText>(field).unwrap().value().to_string(), "Wren 2");
    Ok(())
}

/// Pins virtual gamepads: games see an ordinary gamepad, whose left stick moves the
/// player, and a disconnected pad stops counting.
#[test]
fn a_virtual_gamepad_moves_the_player() -> Result<(), DriveError> {
    let mut bw = playing()?;
    let pad = bw.connect_gamepad()?;
    assert!(bw.world().get::<Gamepad>(pad.entity()).is_some());
    bw.gamepad(pad).set_axis(GamepadAxis::LeftStickX, 1.0)?;
    bw.step(30)?;
    assert_eq!(player_x(&mut bw), SPEED / 2.0);
    bw.gamepad(pad).press(GamepadButton::South)?.step(1)?;
    assert!(bw.world().get::<Gamepad>(pad.entity()).unwrap().pressed(GamepadButton::South));
    bw.gamepad(pad).release(GamepadButton::South)?.step(1)?;
    assert!(!bw.world().get::<Gamepad>(pad.entity()).unwrap().pressed(GamepadButton::South));
    bw.gamepad(pad).disconnect()?.step(1)?;
    assert!(bw.world().get::<Gamepad>(pad.entity()).is_none());
    Ok(())
}

/// Pins that gamepads plugged into the machine never reach a driven run: a driven app has
/// none of Bevy's gilrs systems, whose public mark is the `RumbleSystems` set it adds to
/// `PostUpdate`. The plugin's resources are private, and system names need Bevy's debug
/// feature.
#[test]
fn headless_leaves_real_gamepads_out() -> Result<(), DriveError> {
    assert!(DefaultPlugins.build().enabled::<bevy::gilrs::GilrsPlugin>(), "the test needs gilrs in the default plugins");
    let mut bw = meadow()?;
    bw.step(1)?;
    let post_update = bw.world().resource::<bevy::ecs::schedule::Schedules>().get(PostUpdate).unwrap();
    assert!(!post_update.graph().system_sets.contains(bevy::gilrs::RumbleSystems));
    Ok(())
}

/// Pins the report: each input call appears with its frame.
#[test]
fn input_calls_appear_in_the_report() -> Result<(), DriveError> {
    let mut bw = playing()?;
    let out = bw.out().to_path_buf();
    // `playing` took two steps, the hold takes three, and the connection one.
    bw.hold(KeyCode::KeyW, 3)?;
    let pad = bw.connect_gamepad()?;
    bw.gamepad(pad).set_axis(GamepadAxis::LeftStickY, -0.5)?;
    drop(bw);
    let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap();
    let calls: Vec<(String, u64)> = report["calls"].as_array().unwrap().iter().map(|c| (c["call"].as_str().unwrap().to_string(), c["frame"].as_u64().unwrap())).collect();
    let pad_name = format!("{}", pad.entity());
    assert!(calls.contains(&("hold(KeyW, 3)".to_string(), 2)), "{calls:?}");
    assert!(calls.contains(&("connect_gamepad()".to_string(), 5)), "{calls:?}");
    assert!(calls.contains(&(format!("gamepad({pad_name}).set_axis(LeftStickY, -0.5)"), 6)), "{calls:?}");
    Ok(())
}
