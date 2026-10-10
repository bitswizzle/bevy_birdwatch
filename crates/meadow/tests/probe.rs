//! Probes, exercised on Meadow and a small app through the public API only.

use bevy::prelude::*;
use bevy_birdwatch::{headless, AddProbe, DriveError, Driver, Select};
use meadow::Screen;

/// Every probe change a report records: the frame, the probe, and its new value.
fn changes(report: &serde_json::Value) -> Vec<(u64, String, String)> {
    report["probes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["frame"].as_u64().unwrap(), c["probe"].as_str().unwrap().to_string(), c["value"].as_str().unwrap().to_string()))
        .collect()
}

fn report_of(out: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap()
}

/// Pins the report's probe changes: each change of Meadow's screen and score probes is
/// recorded once, on the frame the game's state changed, starting with the values at
/// frame 0.
#[test]
fn probe_changes_are_recorded_on_their_frame() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow::app(headless(DefaultPlugins.build())))?;
    let out = bw.out().to_path_buf();
    bw.step(2)?;
    bw.click(Select::id("play"))?;
    bw.step_until(5, |world| *world.resource::<State<Screen>>().get() == Screen::Playing)?;
    let playing_from = bw.frame();
    bw.keyboard().press(KeyCode::KeyD)?;
    bw.step_until(60, |world| world.resource::<meadow::Score>().seeds == 1)?;
    let seed_at = bw.frame();
    drop(bw);

    let changes = changes(&report_of(&out));
    let of = |probe: &str| changes.iter().filter(|(_, p, _)| p == probe).map(|(f, _, v)| (*f, v.clone())).collect::<Vec<_>>();
    assert_eq!(of("screen"), [(0, "Menu".to_string()), (playing_from, "Playing".to_string())]);
    let score = of("score");
    assert_eq!(score.first().map(|(f, v)| (*f, v.as_str())), Some((0, "0 seeds, 0 birds")));
    assert_eq!(score.last().map(|(f, v)| (*f, v.as_str())), Some((seed_at, "1 seeds, 0 birds")));
    Ok(())
}

/// Pins reading a probe now, and the error for a name the app did not register.
#[test]
fn a_probe_reads_its_current_value() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow::app(headless(DefaultPlugins.build())))?;
    bw.step(1)?;
    assert_eq!(bw.probe("screen")?, "Menu");
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(1)?;
    assert_eq!(bw.probe("screen")?, "Playing");
    let DriveError::UnknownProbe { name, known } = bw.probe("lives").unwrap_err() else { panic!("not an unknown probe") };
    assert_eq!((name.as_str(), known), ("lives", vec!["screen".to_string(), "score".to_string()]));
    Ok(())
}

/// A resource the app inserts only later.
#[derive(Resource)]
struct Weather(&'static str);

/// Pins the probe contract a game keeps: a probe registered before the resource it reads
/// exists reads a value of its own instead of panicking, and its change is recorded once
/// the resource arrives.
#[test]
fn a_probe_may_read_a_resource_that_does_not_exist_yet() -> Result<(), DriveError> {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).add_probe("weather", |world| world.get_resource::<Weather>().map_or("unknown".into(), |w| w.0.to_string()));
    let mut bw = Driver::new(app)?;
    let out = bw.out().to_path_buf();
    bw.step(2)?;
    assert_eq!(bw.probe("weather")?, "unknown");
    bw.world_mut().insert_resource(Weather("rain"));
    bw.step(1)?;
    drop(bw);
    assert_eq!(changes(&report_of(&out)), [(0, "weather".to_string(), "unknown".to_string()), (3, "weather".to_string(), "rain".to_string())]);
    Ok(())
}
