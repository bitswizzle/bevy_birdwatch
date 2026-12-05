# birdwatch-diff

Which pixels differ between two shots of a Bevy game, as
[bevy_birdwatch](https://crates.io/crates/bevy_birdwatch) re-exports it and the
`birdwatch diff` command of [birdwatch-cli](https://crates.io/crates/birdwatch-cli) prints
it: how many pixels differ, the box around them, and an image with them marked. It also
measures the colours of an image, each channel's mean, spread, and range, for
`birdwatch measure` and `Driver::measure`.

It depends only on `image`, so the command line compares shots without linking Bevy. A
game's tests use it through `bevy_birdwatch::diff`.

Licensed under either the MIT license or the Apache License 2.0, at your option.
