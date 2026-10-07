//! PROTOTYPE: Meadow in a normal window, for playing it by hand.

use bevy::prelude::*;

fn main() -> AppExit {
    App::new().add_plugins((DefaultPlugins, birdwatch_demo::MeadowPlugin)).run()
}
