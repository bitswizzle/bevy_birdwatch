//! Selectors and pointer input, exercised on Meadow through the public API only.

use bevy::prelude::*;
use bevy_birdwatch::{headless, DriveError, Driver, Select};
use meadow::{Bird, Journal, Screen, Score};

fn meadow() -> Result<Driver, DriveError> {
    Driver::new(meadow::app(headless(DefaultPlugins.build())))
}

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
/// take three, a drag seven, and a scroll two.
#[test]
fn pointer_actions_take_their_documented_steps() -> Result<(), DriveError> {
    let mut bw = journal()?;
    let steps = |bw: &mut Driver, action: &dyn Fn(&mut Driver) -> Result<(), DriveError>| -> Result<u64, DriveError> {
        let before = bw.frame();
        action(bw)?;
        Ok(bw.frame() - before)
    };
    assert_eq!(steps(&mut bw, &|bw| bw.click(Select::id("basket")).map(drop))?, 3);
    assert_eq!(steps(&mut bw, &|bw| bw.click_at(Vec2::new(10.0, 10.0)).map(drop))?, 3);
    assert_eq!(steps(&mut bw, &|bw| bw.drag(Select::id("basket"), Vec2::new(10.0, 10.0)).map(drop))?, 7);
    assert_eq!(steps(&mut bw, &|bw| bw.scroll(Select::id("journal-list"), Vec2::new(0.0, -40.0)).map(drop))?, 2);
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
    bw.click(Select::id("play"))?;
    drop(bw);
    let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap();
    let calls = report["calls"].as_array().unwrap();
    let click = calls.iter().find(|c| c["call"] == "click(id:\"play\")").expect("the click is recorded");
    assert_eq!(click["frame"], 2);
    let resolved = click["resolved"].as_array().unwrap();
    assert_eq!(resolved.len(), 1);
    assert!(resolved[0].as_str().unwrap().starts_with(&format!("{play} at (")), "resolved: {resolved:?}");
    let find = calls.iter().find(|c| c["call"] == "find(id:\"play\")").expect("the find is recorded");
    assert_eq!(find["resolved"][0], play.to_string());
    Ok(())
}
