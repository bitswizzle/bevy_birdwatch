//! Helpers the test files share. Each test file builds as its own crate and uses only some
//! of them, so the rest would warn as dead code there.
#![allow(dead_code)]

use std::path::Path;

use bevy::prelude::*;
use bevy_birdwatch::{headless, DriveError, Driver};
use meadow::Screen;

/// A driver on Meadow, built as a game builds its app for a driven run.
pub fn meadow() -> Result<Driver, DriveError> {
    Driver::new(meadow::app(headless(DefaultPlugins.build(), default())))
}

/// A driver on Meadow's round, two steps after it left the menu for it.
pub fn playing() -> Result<Driver, DriveError> {
    let mut bw = meadow()?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step(2)?;
    Ok(bw)
}

/// The report a dropped driver wrote into `out`.
pub fn report(out: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap()
}

/// Every call in `report`, in order, as `<call> at <frame>`, followed by `: <error>` for
/// a call that failed.
pub fn calls(report: &serde_json::Value) -> Vec<String> {
    report["calls"].as_array().unwrap().iter().map(|c| {
        let call = format!("{} at {}", c["call"].as_str().unwrap(), c["frame"]);
        match c["error"].as_str() {
            Some(error) => format!("{call}: {error}"),
            None => call,
        }
    }).collect()
}
