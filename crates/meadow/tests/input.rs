//! Keyboard and gamepad input, exercised on Meadow through the public API only.

use bevy::{input::{gamepad::GamepadAxis, keyboard::Key, ButtonState}, prelude::*};
use bevy_birdwatch::{headless, DriveError, Driver, Select};
use meadow::{Player, Screen, SPEED};

mod common;

use common::{meadow, playing};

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
    bw.keyboard().hold(KeyCode::KeyD, 30)?;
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
    bw.keyboard().press(KeyCode::Escape)?.step(1)?.keyboard().release(KeyCode::Escape)?.step(1)?;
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
    bw.keyboard().type_text("Wren 2")?;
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
    bw.keyboard().hold(KeyCode::KeyW, 3)?;
    let pad = bw.connect_gamepad()?;
    bw.gamepad(pad).set_axis(GamepadAxis::LeftStickY, -0.5)?;
    drop(bw);
    let report = common::report(&out);
    let calls: Vec<(String, u64)> = report["calls"].as_array().unwrap().iter().map(|c| (c["call"].as_str().unwrap().to_string(), c["frame"].as_u64().unwrap())).collect();
    let pad_name = format!("{}", pad.entity());
    assert!(calls.contains(&("keyboard().hold(KeyW, 3)".to_string(), 2)), "{calls:?}");
    assert!(calls.contains(&("connect_gamepad()".to_string(), 5)), "{calls:?}");
    assert!(calls.contains(&(format!("gamepad({pad_name}).set_axis(LeftStickY, -0.5)"), 6)), "{calls:?}");
    Ok(())
}

/// Every left-button press and release Bevy's mouse input saw, with the frame it saw it on.
#[derive(Resource, Default)]
struct MouseLog(Vec<(&'static str, u32)>);

/// Meadow with a system that logs `ButtonInput<MouseButton>` each frame.
fn logging_mouse() -> Result<Driver, DriveError> {
    let mut app = meadow::app(headless(DefaultPlugins.build(), default()));
    app.init_resource::<MouseLog>().add_systems(Update, |buttons: Res<ButtonInput<MouseButton>>, mut log: ResMut<MouseLog>, mut frame: Local<u32>| {
        *frame += 1;
        for (button, down, up) in [(MouseButton::Left, "left down", "left up"), (MouseButton::Right, "right down", "right up")] {
            if buttons.just_pressed(button) { log.0.push((down, *frame)); }
            if buttons.just_released(button) { log.0.push((up, *frame)); }
        }
    });
    Driver::new(app)
}

/// Pins #9: a click presses and releases the left button in Bevy's mouse input as a real
/// mouse would, one step apart. Picking still sees one click per click, which the journal
/// test's counters in `pointer.rs` pin.
#[test]
fn a_click_presses_the_mouse_button() -> Result<(), DriveError> {
    let mut bw = logging_mouse()?;
    bw.step(2)?;
    bw.click(Select::id("play"))?;
    bw.step(1)?;
    assert_eq!(bw.world().resource::<MouseLog>().0, [("left down", 4), ("left up", 5)]);
    assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing);
    Ok(())
}

/// Pins the mouse handle: a held button stays down for exactly the steps asked, and the
/// release reaches the game on the step after, as a held key does.
#[test]
fn the_mouse_holds_a_button_for_its_steps() -> Result<(), DriveError> {
    let mut bw = logging_mouse()?;
    bw.step(2)?;
    let before = bw.frame();
    bw.mouse().hold(MouseButton::Right, 10)?;
    assert_eq!(bw.frame() - before, 10);
    bw.step(1)?;
    assert_eq!(bw.world().resource::<MouseLog>().0, [("right down", 3), ("right up", 13)]);
    bw.mouse().press(MouseButton::Right)?.step(1)?.mouse().release(MouseButton::Right)?.step(1)?;
    assert_eq!(bw.world().resource::<MouseLog>().0[2..], [("right down", 14), ("right up", 15)]);
    let out = bw.out().to_path_buf();
    drop(bw);
    let report = std::fs::read_to_string(out.join("report.json")).unwrap();
    assert!(report.contains("\"mouse().hold(Right, 10)\""), "the report names the call after its handle");
    Ok(())
}

/// Pins drags in Bevy's mouse input: the left button is down from the drag's press to its
/// release, five steps later, as `drag` presses, moves four times, and releases.
#[test]
fn a_drag_holds_the_left_button() -> Result<(), DriveError> {
    let mut bw = logging_mouse()?;
    bw.step(2)?;
    bw.click(Select::id("journal"))?.step(2)?;
    let before = bw.world().resource::<MouseLog>().0.len();
    bw.drag(Select::id("feather"), Select::id("basket"))?.step(1)?;
    let log = &bw.world().resource::<MouseLog>().0[before..];
    let [("left down", down), ("left up", up)] = log[..] else { panic!("not one press and one release: {log:?}") };
    assert_eq!(up - down, 5);
    Ok(())
}

/// Every key message the game read, in order.
#[derive(Resource, Default)]
struct KeyMessages(Vec<bevy::input::keyboard::KeyboardInput>);

/// A game on `MinimalPlugins` with Bevy's input plugin, which logs every key message.
fn logging_keys() -> Result<Driver, DriveError> {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::input::InputPlugin)).init_resource::<KeyMessages>().add_systems(Update, |mut read: MessageReader<bevy::input::keyboard::KeyboardInput>, mut log: ResMut<KeyMessages>| log.0.extend(read.read().cloned()));
    Driver::new(app)
}

/// The logical key and text of the last key message the game read, a press in the tests
/// that call it.
fn last_key(bw: &Driver) -> (Key, Option<String>) {
    let message = bw.world().resource::<KeyMessages>().0.last().expect("a key message").clone();
    (message.logical_key, message.text.map(|text| text.to_string()))
}

/// Pins #57: function keys have logical keys of their own, so `ButtonInput<Key>` tells
/// them apart. Before the fix both arrived as one unidentified key, so releasing F1 also
/// released F2.
#[test]
fn held_function_keys_stay_apart_in_logical_input() -> Result<(), DriveError> {
    let mut bw = logging_keys()?;
    bw.keyboard().press(KeyCode::F1)?.keyboard().press(KeyCode::F2)?.step(1)?;
    bw.keyboard().release(KeyCode::F1)?.step(1)?;
    let keys = bw.world().resource::<ButtonInput<Key>>();
    assert!(!keys.pressed(Key::F1), "F1 still reads down");
    assert!(keys.pressed(Key::F2), "releasing F1 released F2");
    Ok(())
}

/// Pins #57's punctuation: Comma arrives as the logical key and text `,`, as a US layout
/// gives it.
#[test]
fn punctuation_keys_carry_their_character() -> Result<(), DriveError> {
    let mut bw = logging_keys()?;
    bw.keyboard().press(KeyCode::Comma)?.step(1)?;
    assert_eq!(last_key(&bw), (Key::Character(",".into()), Some(",".into())));
    Ok(())
}

/// Pins #57's keypad: with NumLock taken as on, Numpad7 types `7` and reads as the
/// logical key `7`.
#[test]
fn keypad_digits_carry_their_digit() -> Result<(), DriveError> {
    let mut bw = logging_keys()?;
    bw.keyboard().press(KeyCode::Numpad7)?.step(1)?;
    assert_eq!(last_key(&bw), (Key::Character("7".into()), Some("7".into())));
    assert!(bw.world().resource::<ButtonInput<Key>>().pressed(Key::Character("7".into())));
    Ok(())
}

/// Pins the documented rule that `type_text` sends an uppercase letter on its letter key,
/// with the uppercase character as logical key and text, and without a Shift press.
#[test]
fn an_uppercase_letter_arrives_without_shift() -> Result<(), DriveError> {
    let mut bw = logging_keys()?;
    bw.keyboard().type_text("W")?;
    let messages = &bw.world().resource::<KeyMessages>().0;
    let seen: Vec<_> = messages.iter().map(|m| (m.key_code, m.logical_key.clone(), m.state, m.text.as_ref().map(ToString::to_string))).collect();
    let w = Key::Character("W".into());
    assert_eq!(seen, [(KeyCode::KeyW, w.clone(), ButtonState::Pressed, Some("W".into())), (KeyCode::KeyW, w, ButtonState::Released, None)]);
    Ok(())
}
