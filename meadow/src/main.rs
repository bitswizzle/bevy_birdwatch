//! Meadow in a normal window, for playing it by hand, or served to the `birdwatch`
//! command line with `--birdwatch`.

use bevy::prelude::*;

fn main() -> AppExit {
    if std::env::args().any(|arg| arg == "--birdwatch") {
        bevy_birdwatch::serve(meadow::app(bevy_birdwatch::headless(DefaultPlugins.build())));
    }
    meadow::app(DefaultPlugins.build()).run()
}
