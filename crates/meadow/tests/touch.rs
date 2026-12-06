//! Touch input on Meadow through the public API only: fingers reach Bevy's `Touches` and
//! picking's touch pointers as a phone's touch screen's do (#99).

use bevy::{input::touch::Touches, picking::pointer::PointerId, prelude::*};
use bevy_birdwatch::{DriveError, Driver, Select};
use meadow::{Journal, Screen};

mod common;

use common::meadow;

fn screen(bw: &Driver) -> Screen {
    *bw.world().resource::<State<Screen>>().get()
}

/// The ids of the fingers `Touches` holds down, in order.
fn pressed(bw: &Driver) -> Vec<u64> {
    let mut ids: Vec<u64> = bw.world().resource::<Touches>().iter().map(|touch| touch.id()).collect();
    ids.sort();
    ids
}

/// Pins #99's first criterion: a tap on a button presses it through picking, as a click
/// does.
#[test]
fn tapping_play_starts_a_round() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.tap(Select::text("PLAY"))?;
    bw.step(1)?;
    assert_eq!(screen(&bw), Screen::Playing);
    Ok(())
}

/// The ids of picking's touch pointers, in order.
fn touch_pointers(bw: &mut Driver) -> Vec<u64> {
    let world = bw.world_mut();
    let mut ids: Vec<u64> = world.query::<&PointerId>().iter(world).filter_map(PointerId::get_touch_id).collect();
    ids.sort();
    ids
}

/// Pins #99's second criterion: two fingers held at once both show in `Touches`, each where
/// it went down, and lifting one leaves the other. Meadow's window has a scale factor of 1,
/// so the logical positions `Touches` holds equal the shot's pixels. Picking holds a touch
/// pointer per finger down, and despawns a lifted finger's.
#[test]
fn two_held_fingers_both_show_in_touches() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.touch(0).down(Vec2::new(100.0, 100.0))?.touch(1).down(Vec2::new(300.0, 200.0))?.step(1)?;
    assert_eq!(pressed(&bw), [0, 1]);
    let touches = bw.world().resource::<Touches>();
    assert_eq!(touches.get_pressed(0).unwrap().position(), Vec2::new(100.0, 100.0));
    assert_eq!(touches.get_pressed(1).unwrap().position(), Vec2::new(300.0, 200.0));
    assert_eq!(touch_pointers(&mut bw), [0, 1]);

    bw.touch(1).move_to(Vec2::new(320.0, 220.0))?.step(1)?;
    assert_eq!(bw.world().resource::<Touches>().get_pressed(1).unwrap().position(), Vec2::new(320.0, 220.0));

    bw.touch(0).up()?.step(1)?;
    assert_eq!(pressed(&bw), [1]);
    assert!(bw.world().resource::<Touches>().just_released(0));
    assert_eq!(touch_pointers(&mut bw), [1]);
    bw.touch(1).up()?.step(1)?;
    assert_eq!(pressed(&bw), Vec::<u64>::new());
    assert_eq!(touch_pointers(&mut bw), Vec::<u64>::new());
    Ok(())
}

/// Pins the finger errors: a finger cannot go down twice, nor move or lift before it went
/// down, and a failed call sends nothing.
#[test]
fn a_finger_goes_down_once_and_lifts_once() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    assert_eq!(bw.touch(3).up().unwrap_err(), DriveError::FingerNotDown { id: 3 });
    assert_eq!(bw.touch(3).move_to(Vec2::new(5.0, 5.0)).unwrap_err(), DriveError::FingerNotDown { id: 3 });
    bw.touch(3).down(Vec2::new(5.0, 5.0))?;
    assert_eq!(bw.touch(3).down(Vec2::new(9.0, 9.0)).unwrap_err(), DriveError::FingerAlreadyDown { id: 3 });
    bw.step(1)?;
    assert_eq!(bw.world().resource::<Touches>().get_pressed(3).unwrap().position(), Vec2::new(5.0, 5.0));
    Ok(())
}

/// Pins swipes through picking: a swipe from the feather to the basket drags the feather
/// and drops it there, as a mouse drag does, since picking drags touch pointers too.
#[test]
fn swiping_the_feather_drops_it_in_the_basket() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.click(Select::id("journal"))?;
    bw.step(2)?;
    bw.swipe(Select::id("feather"), Select::id("basket"), 4)?;
    assert!(bw.world().resource::<Journal>().feather_in_basket);
    Ok(())
}

/// Pins the step counts the touch actions document: a tap takes two, a swipe its moves
/// and two more, and a swipe of no moves still moves once. A finger's own calls take none.
#[test]
fn touch_actions_take_their_documented_steps() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    let steps = |bw: &mut Driver, action: &dyn Fn(&mut Driver) -> Result<(), DriveError>| -> Result<u64, DriveError> {
        let before = bw.frame();
        action(bw)?;
        Ok(bw.frame() - before)
    };
    assert_eq!(steps(&mut bw, &|bw| bw.tap(Vec2::new(10.0, 10.0)).map(drop))?, 2);
    assert_eq!(steps(&mut bw, &|bw| bw.swipe(Vec2::new(10.0, 10.0), Vec2::new(200.0, 10.0), 6).map(drop))?, 8);
    assert_eq!(steps(&mut bw, &|bw| bw.swipe(Vec2::new(10.0, 10.0), Vec2::new(200.0, 10.0), 0).map(drop))?, 3);
    assert_eq!(steps(&mut bw, &|bw| bw.touch(0).down(Vec2::new(10.0, 10.0))?.touch(0).move_to(Vec2::new(20.0, 10.0))?.touch(0).up().map(drop))?, 0);
    Ok(())
}

/// Pins that a tap takes a finger no other holds: with finger 0 down, the tap's finger
/// lifts and finger 0 stays down.
#[test]
fn a_tap_leaves_a_held_finger_down() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.touch(0).down(Vec2::new(10.0, 10.0))?;
    bw.tap(Vec2::new(200.0, 200.0))?;
    assert_eq!(pressed(&bw), [0]);
    Ok(())
}

/// Pins the report: a finger's calls and the shorthands appear as written, with what
/// their targets resolved to.
#[test]
fn touch_actions_appear_in_the_report() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    let out = bw.out().to_path_buf();
    bw.step(2)?;
    bw.touch(2).down(Vec2::new(30.0, 40.0))?.touch(2).up()?;
    bw.tap(Select::id("play"))?;
    bw.swipe(Vec2::new(1.0, 2.0), Vec2::new(3.0, 4.0), 2)?;
    drop(bw);
    let calls = common::calls(&common::report(&out));
    assert_eq!(calls, ["step(2) at 0", "touch(2).down(30, 40) at 2", "touch(2).up() at 2", "tap(id:\"play\") at 2", "swipe((1, 2), (3, 4), 2) at 4"]);
    Ok(())
}

/// Pins a finger id lifted and put down again before the step that retires its picking
/// pointer: retiring the old pointer drops the id from picking's `PointerMap`, whatever
/// entity holds it (bevy_picking 0.20, `PointerId`'s remove hook), which would unmap the
/// new finger's pointer. So the id stays taken until that step has run.
#[test]
fn a_lifted_id_goes_down_again_after_the_next_step() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.touch(7).down(Vec2::new(100.0, 100.0))?.step(1)?;
    bw.touch(7).up()?;
    assert_eq!(bw.touch(7).down(Vec2::new(200.0, 200.0)).unwrap_err(), DriveError::FingerLifting { id: 7 });
    bw.step(1)?;
    bw.touch(7).down(Vec2::new(200.0, 200.0))?.step(1)?;
    assert_eq!(pressed(&bw), [7]);
    assert_eq!(touch_pointers(&mut bw), [7], "finger 7 has no picking pointer");
    Ok(())
}

/// Pins a swipe right after a lift: the swipe takes another id than the one just lifted,
/// so its pointer lives until its own lift, and the feather it drags lands in the basket.
/// On the lifted id, picking despawned the swipe's pointer after its first step, and the
/// drag never reached the basket.
#[test]
fn a_swipe_after_a_lift_keeps_its_pointer() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.click(Select::id("journal"))?;
    bw.step(2)?;
    bw.touch(0).down(Vec2::new(10.0, 10.0))?.step(1)?;
    bw.touch(0).up()?.swipe(Select::id("feather"), Select::id("basket"), 4)?;
    assert!(bw.world().resource::<Journal>().feather_in_basket, "the swipe dropped the feather elsewhere");
    assert_eq!(touch_pointers(&mut bw), Vec::<u64>::new());
    Ok(())
}

/// Pins a finger lifted after the game turned touch off in picking's settings: the driver
/// retires the pointer it spawned, which picking's own cleanup skips while touch is off.
#[test]
fn a_finger_lifted_with_touch_picking_off_leaves_no_pointer() -> Result<(), DriveError> {
    use bevy::picking::input::PointerInputSettings;
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.touch(0).down(Vec2::new(10.0, 10.0))?.step(1)?;
    assert_eq!(touch_pointers(&mut bw), [0]);
    bw.world_mut().resource_mut::<PointerInputSettings>().is_touch_enabled = false;
    bw.touch(0).up()?.step(1)?;
    assert_eq!(pressed(&bw), Vec::<u64>::new());
    assert_eq!(touch_pointers(&mut bw), Vec::<u64>::new(), "the lifted finger's pointer stayed");
    Ok(())
}

/// The targets of every drag start picking sent for `pointer`, from when this is called.
fn record_drag_starts(bw: &mut Driver, pointer: PointerId) -> std::sync::Arc<std::sync::Mutex<Vec<Entity>>> {
    use bevy::picking::events::PointerDragStart;
    let targets = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = targets.clone();
    bw.world_mut().add_observer(move |drag: On<PointerDragStart>| {
        if drag.pointer.id == pointer { seen.lock().unwrap().push(drag.entity); }
    });
    targets
}

/// Pins a finger that pressed PLAY and lifted while the game had touch turned off in
/// picking's settings, followed by the same id going down elsewhere once touch is on again.
/// The lift cancels the pointer's press, so PLAY is not clicked, and moving the new finger
/// drags nothing from PLAY. Picking's own cleanup, which retires touch pointers by id when it
/// reads a lift, would also take the new finger's pointer: at a frame time of 1 ms the lift
/// stays in Bevy's message buffer until touch is on again (bevy_picking 0.20,
/// `deactivate_touch_pointers`), so the driver retires its pointers by entity instead.
fn lift_with_touch_picking_off_then_reuse_the_id(frame_time: std::time::Duration) -> Result<(), DriveError> {
    use bevy::picking::{input::PointerInputSettings, pointer::PointerMap};
    let mut bw = Driver::builder(meadow::app(bevy_birdwatch::headless(DefaultPlugins.build(), default()))).frame_time(frame_time).build()?;
    bw.step(2)?;
    let play = bw.find(Select::id("play"))?;
    let drag_starts = record_drag_starts(&mut bw, PointerId::Touch(7));
    bw.touch(7).down(Select::id("play"))?.step(1)?;
    bw.world_mut().resource_mut::<PointerInputSettings>().is_touch_enabled = false;
    bw.touch(7).up()?.step(1)?;
    assert_eq!(screen(&bw), Screen::Menu, "the lift clicked PLAY although the game turned touch picking off");
    bw.world_mut().resource_mut::<PointerInputSettings>().is_touch_enabled = true;
    bw.touch(7).down(Vec2::new(40.0, 40.0))?.step(1)?;
    bw.touch(7).move_to(Vec2::new(120.0, 60.0))?.step(1)?;
    assert_eq!(pressed(&bw), [7]);
    assert_eq!(touch_pointers(&mut bw), [7], "finger 7 has no picking pointer");
    assert!(bw.world().resource::<PointerMap>().get_entity(PointerId::Touch(7)).is_some(), "picking's pointer map lost finger 7");
    assert!(!drag_starts.lock().unwrap().contains(&play), "the new finger dragged PLAY, which the lifted one pressed");
    bw.touch(7).up()?.step(1)?;
    assert_eq!(touch_pointers(&mut bw), Vec::<u64>::new());
    Ok(())
}

#[test]
fn a_lift_with_touch_picking_off_clears_the_press_at_the_default_frame_time() -> Result<(), DriveError> {
    lift_with_touch_picking_off_then_reuse_the_id(std::time::Duration::from_secs_f64(1.0 / 60.0))
}

#[test]
fn a_lift_with_touch_picking_off_spares_the_next_pointer_at_1_ms() -> Result<(), DriveError> {
    lift_with_touch_picking_off_then_reuse_the_id(std::time::Duration::from_millis(1))
}
