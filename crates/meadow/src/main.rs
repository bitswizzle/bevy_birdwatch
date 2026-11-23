//! Meadow in a normal window, for playing it by hand, or served to the `birdwatch`
//! command line when `birdwatch start` runs it.

use bevy::prelude::*;

fn main() -> AppExit {
    if bevy_birdwatch::serving() {
        bevy_birdwatch::serve(meadow::app(bevy_birdwatch::headless(DefaultPlugins.build(), default())));
    }
    meadow::app(DefaultPlugins.build()).run()
}
