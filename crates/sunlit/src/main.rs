//! The sunlit scene in a normal window, or served to the `birdwatch` command line
//! when `birdwatch start` runs it.

use bevy::prelude::*;

fn main() -> AppExit {
    if bevy_birdwatch::serving() {
        bevy_birdwatch::serve(sunlit::app(bevy_birdwatch::headless(DefaultPlugins.build(), default()), true));
    }
    sunlit::app(DefaultPlugins.build(), true).run()
}
