//! Selectors and pointer input, exercised on Meadow through the public API only.

use bevy::prelude::*;
use bevy_birdwatch::{headless, DriveError, Driver, Select};
use meadow::{Bird, Journal, Screen, Score};

mod common;

use common::meadow;

fn screen(bw: &Driver) -> Screen {
    *bw.world().resource::<State<Screen>>().get()
}

/// A driver on Meadow's journal, opened from the menu.
fn journal() -> Result<Driver, DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.click(Select::id("journal"))?;
    bw.step(2)?;
    assert_eq!(screen(&bw), Screen::Journal);
    Ok(bw)
}

/// Pins clicks through Bevy's picking on a UI node found by its test id.
#[test]
fn clicking_a_test_id_presses_that_button() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.click(Select::id("play"))?;
    bw.step(1)?;
    assert_eq!(screen(&bw), Screen::Playing);
    Ok(())
}

/// Pins clicks on a world entity found by its `Name`, through the camera that shows it.
#[test]
fn clicking_a_bird_by_name_spots_it() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(2)?;
    bw.click(Select::name("Robin"))?;
    assert_eq!(bw.world().resource::<Score>().birds, 1);
    let robin = bw.find(Select::name("Robin"))?;
    assert!(bw.world().get::<Bird>(robin).unwrap().spotted);
    Ok(())
}

/// Pins #65 for world clicks: the driver places a click through the camera Bevy's picking
/// casts rays through, so an inactive camera of a higher order does not count. The click
/// landed where that camera, moved aside, would have shown Robin, and missed.
#[test]
fn a_click_ignores_an_inactive_camera() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(2)?;
    bw.world_mut().spawn((Camera2d, Camera { order: 1, is_active: false, ..default() }, Transform::from_xyz(200.0, 0.0, 0.0)));
    bw.step(1)?;
    bw.click(Select::name("Robin"))?;
    assert_eq!(bw.world().resource::<Score>().birds, 1);
    Ok(())
}

/// Pins ambiguity: two visible "OK" texts are an error listing both with their positions,
/// and scoping the selector to one panel's subtree picks that panel's button.
#[test]
fn a_repeated_label_needs_a_scope() -> Result<(), DriveError> {
    let mut bw = journal()?;
    let DriveError::Ambiguous { count, matches, .. } = bw.click(Select::text("OK")).unwrap_err() else { panic!("not ambiguous") };
    assert_eq!((count, matches.len()), (2, 2));
    assert!(matches.iter().all(|m| m.text.as_deref() == Some("OK")));
    assert_ne!(matches[0].position, matches[1].position);
    bw.click(Select::text("OK").within(Select::id("right-panel")))?;
    assert_eq!(*bw.world().resource::<Journal>(), Journal { left_oks: 0, right_oks: 1, feather_in_basket: false });
    Ok(())
}

/// Pins that a selector matching nothing lists what could have matched.
#[test]
fn an_unknown_test_id_lists_the_known_ones() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    let DriveError::NoMatch { candidates, .. } = bw.click(Select::id("settings")).unwrap_err() else { panic!("not a missing match") };
    let mut ids: Vec<String> = candidates.iter().filter_map(|c| c.test_id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["journal", "play", "quit"]);
    // A button's label is the text below it.
    let play = candidates.iter().find(|c| c.test_id.as_deref() == Some("play")).unwrap();
    assert_eq!(play.text.as_deref(), Some("PLAY"));
    Ok(())
}

/// Pins component selectors and a stable `nth`: the same bird on every run.
#[test]
fn nth_picks_the_same_bird_every_run() -> Result<(), DriveError> {
    let mut names = Vec::new();
    for _ in 0..2 {
        let mut bw = meadow()?;
        bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
        bw.step(2)?;
        assert_eq!(bw.find_all(Select::with::<Bird>())?.len(), 3);
        let bird = bw.find(Select::with::<Bird>().nth(2))?;
        names.push(bw.world().get::<Name>(bird).unwrap().as_str().to_string());
    }
    assert_eq!(names[0], names[1]);
    Ok(())
}

/// Pins drags: the dragged node's drag observer moves it along, and releasing over
/// another node fires that node's drop observer.
#[test]
fn dragging_the_feather_drops_it_in_the_basket() -> Result<(), DriveError> {
    let mut bw = journal()?;
    let feather = bw.find(Select::id("feather"))?;
    let before = bw.world().get::<UiGlobalTransform>(feather).unwrap().translation;
    bw.drag(Select::id("feather"), Select::id("basket"))?;
    assert!(bw.world().resource::<Journal>().feather_in_basket);
    bw.step(1)?;
    assert_ne!(bw.world().get::<UiGlobalTransform>(feather).unwrap().translation, before, "the feather did not move");
    Ok(())
}

/// Pins the step counts the pointer actions document: a click and a click at a position
/// take three, a drag seven, a scroll two, and pointing one.
#[test]
fn pointer_actions_take_their_documented_steps() -> Result<(), DriveError> {
    let mut bw = journal()?;
    let steps = |bw: &mut Driver, action: &dyn Fn(&mut Driver) -> Result<(), DriveError>| -> Result<u64, DriveError> {
        let before = bw.frame();
        action(bw)?;
        Ok(bw.frame() - before)
    };
    assert_eq!(steps(&mut bw, &|bw| bw.click(Select::id("basket")).map(drop))?, 3);
    assert_eq!(steps(&mut bw, &|bw| bw.click(Vec2::new(10.0, 10.0)).map(drop))?, 3);
    assert_eq!(steps(&mut bw, &|bw| bw.drag(Select::id("basket"), Vec2::new(10.0, 10.0)).map(drop))?, 7);
    assert_eq!(steps(&mut bw, &|bw| bw.scroll(Select::id("journal-list"), Vec2::new(0.0, -40.0)).map(drop))?, 2);
    assert_eq!(steps(&mut bw, &|bw| bw.point_at(Vec2::new(10.0, 10.0)).map(drop))?, 1);
    Ok(())
}

/// Pins scrolls: wheel input over a node reaches its scroll handling.
#[test]
fn scrolling_moves_the_journal_list() -> Result<(), DriveError> {
    let mut bw = journal()?;
    bw.scroll(Select::id("journal-list"), Vec2::new(0.0, -120.0))?;
    let list = bw.find(Select::id("journal-list"))?;
    assert_eq!(bw.world().get::<ScrollPosition>(list).unwrap().y, 120.0);
    Ok(())
}

/// Pins the report: each pointer action appears with its frame and what its selector
/// resolved to, and a find with the entity it found.
#[test]
fn pointer_actions_appear_in_the_report() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    let out = bw.out().to_path_buf();
    bw.step(2)?;
    let play = bw.find(Select::id("play"))?;
    bw.point_at(Vec2::new(30.0, 40.0))?;
    bw.click(Select::id("play"))?;
    drop(bw);
    let report = common::report(&out);
    let calls = report["calls"].as_array().unwrap();
    let click = calls.iter().find(|c| c["call"] == "click(id:\"play\")").expect("the click is recorded");
    assert_eq!(click["frame"], 3);
    let resolved = click["resolved"].as_array().unwrap();
    assert_eq!(resolved.len(), 1);
    assert!(resolved[0].as_str().unwrap().starts_with(&format!("{play} at (")), "resolved: {resolved:?}");
    let pointed = calls.iter().find(|c| c["call"] == "point_at(30, 40)").expect("the point_at is recorded, written as a click at a position is");
    assert_eq!(pointed["resolved"][0], "(30, 40)");
    let find = calls.iter().find(|c| c["call"] == "find(id:\"play\")").expect("the find is recorded");
    assert_eq!(find["resolved"][0], play.to_string());
    Ok(())
}

/// Every cursor position Bevy's `CursorMoved` messages carried, in order.
#[derive(Resource, Default)]
struct CursorLog(Vec<Vec2>);

/// Meadow with a system that logs `CursorMoved`.
fn logging_cursor_moves() -> Result<Driver, DriveError> {
    let mut app = meadow::app(headless(DefaultPlugins.build(), default()));
    app.init_resource::<CursorLog>().add_systems(Update, |mut moves: MessageReader<CursorMoved>, mut log: ResMut<CursorLog>| {
        log.0.extend(moves.read().map(|moved| moved.position));
    });
    Driver::new(app)
}

/// The primary window's cursor position, in logical pixels.
fn cursor(bw: &mut Driver) -> Option<Vec2> {
    let world = bw.world_mut();
    world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>().single(world).unwrap().cursor_position()
}

/// Pins #10: pointing at a position sets the window's cursor position, which games read
/// to aim, and sends `CursorMoved`. Meadow's window has a scale factor of 1, so its
/// logical and physical pixels agree.
#[test]
fn pointing_sets_the_cursor_position() -> Result<(), DriveError> {
    let mut bw = logging_cursor_moves()?;
    bw.step(2)?;
    assert_eq!(cursor(&mut bw), None);
    bw.point_at(Vec2::new(200.0, 150.0))?;
    assert_eq!(cursor(&mut bw), Some(Vec2::new(200.0, 150.0)));
    assert_eq!(bw.world().resource::<CursorLog>().0, [Vec2::new(200.0, 150.0)]);
    Ok(())
}

/// Pins that the cursor stays where the last action left it, as a real mouse's does: on
/// the point a click at a position pressed, and inside a clicked button, steps later.
#[test]
fn the_cursor_stays_where_a_click_left_it() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.step(2)?;
    bw.click(Vec2::new(90.0, 60.0))?.step(10)?;
    assert_eq!(cursor(&mut bw), Some(Vec2::new(90.0, 60.0)));
    let journal = bw.find(Select::id("journal"))?;
    let (centre, size) = {
        let world = bw.world();
        (world.get::<UiGlobalTransform>(journal).unwrap().translation, world.get::<ComputedNode>(journal).unwrap().size())
    };
    bw.click(Select::id("journal"))?.step(10)?;
    let at = cursor(&mut bw).expect("a cursor position after the click");
    assert!((at - centre).abs().cmplt(size / 2.0).all(), "the cursor at {at} is outside the button around {centre}");
    Ok(())
}

/// Pins hover without a click: pointing at a bird fires its hover observer, and pointing
/// away fires its out observer.
#[test]
fn pointing_at_a_bird_hovers_it() -> Result<(), DriveError> {
    let mut bw = meadow()?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(2)?;
    let robin = bw.find(Select::name("Robin"))?;
    bw.point_at(Select::name("Robin"))?;
    assert!(bw.world().get::<Bird>(robin).unwrap().hovered);
    assert!(!bw.world().get::<Bird>(robin).unwrap().spotted, "pointing does not click");
    bw.point_at(Vec2::new(5.0, 5.0))?;
    assert!(!bw.world().get::<Bird>(robin).unwrap().hovered);
    Ok(())
}

/// Pins clicks under a `UiScale` other than 1: the click lands on the selected button.
/// Converting node positions with `ComputedNode::inverse_scale_factor` alone divided them
/// by the `UiScale`, so this click landed up and left of PLAY.
#[test]
fn a_click_lands_under_a_ui_scale() -> Result<(), DriveError> {
    let mut app = meadow::app(headless(DefaultPlugins.build(), default()));
    app.insert_resource(UiScale(1.5));
    let mut bw = Driver::new(app)?;
    bw.step_until(10, |world| world.query::<&Text>().iter(world).any(|text| text.0 == "PLAY"))?;
    bw.step(1)?;
    bw.click(Select::text("PLAY"))?;
    bw.step_until(5, |world| *world.resource::<State<Screen>>().get() == Screen::Playing)?;
    Ok(())
}
