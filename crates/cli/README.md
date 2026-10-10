# birdwatch-cli

The `birdwatch` command line drives a Bevy game served with
[bevy_birdwatch](https://crates.io/crates/bevy_birdwatch), one command per call, so an
agent can explore a game through single shell commands.

```text
cargo install birdwatch-cli
birdwatch start -- cargo run -p my_game   # returns once the game serves
birdwatch ui                              # the visible UI as text
birdwatch click text:PLAY
birdwatch shot menu                       # prints the PNG's path
birdwatch stop                            # the game writes its report
```

The game must call `bevy_birdwatch::serve` when `bevy_birdwatch::serving()` holds. Install
the release of this crate that matches the game's bevy_birdwatch: a game of another
release is refused with exit code 2.

See the [bevy_birdwatch README](https://github.com/bitswizzle/bevy_birdwatch#command-line)
for every command, scripts, sessions, and exit codes.

Licensed under either the MIT license or the Apache License 2.0, at your option.
