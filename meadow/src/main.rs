//! Meadow in a normal window, for playing it by hand.

use bevy::prelude::*;

fn main() -> AppExit {
    meadow::app(DefaultPlugins.build()).run()
}
