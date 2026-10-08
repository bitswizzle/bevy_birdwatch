# bevy_birdwatch

Drive a Bevy game one frame at a time without a window. Tests and agents step the game,
read and change its world with the game's own types, and take shots of what it shows.
Every run leaves a report of what happened.

It targets Bevy 0.19 and follows the latest Bevy release only.

## Set up a game for driven runs

A driven run needs the game's default plugins changed: no OS window, no pipelined
rendering, and cameras that draw into an offscreen image instead of the window. Build the
game's app from a plugin group, so a test can hand it changed plugins:

```rust
use bevy::{app::PluginGroupBuilder, prelude::*};

pub fn app(plugins: PluginGroupBuilder) -> App {
    let mut app = App::new();
    app.add_plugins((plugins, MyGamePlugin));
    app
}

fn main() -> AppExit {
    app(DefaultPlugins.build()).run()
}
```

A test passes `headless(DefaultPlugins.build())` and drives the result:

```rust
use bevy::prelude::*;
use bevy_birdwatch::{headless, DriveError, Driver};

#[test]
fn the_round_starts() -> Result<(), DriveError> {
    let mut bw = Driver::new(my_game::app(headless(DefaultPlugins.build())))?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step_until(60, |world| *world.resource::<State<Screen>>().get() == Screen::Playing)?;
    bw.save_shot("round")?;
    Ok(())
}
```

`headless` keeps the game's own window size, so shots have the window's resolution.

## Step the game

`Driver::step(n)` advances exactly `n` frames. Each step advances game time by the frame
time, 1/60 s unless the driver is built with another:

```rust
let mut bw = Driver::builder(app).frame_time(Duration::from_secs_f64(1.0 / 30.0)).build()?;
```

Game time no longer follows the wall clock, so a run behaves the same on a fast and a slow
machine. `step_until(max_frames, condition)` steps until a condition over the world holds
and returns how many steps it took.

Every call that can fail returns `Result<_, DriveError>`. A step fails when the game asks
to exit.

## Take shots

`shot()` returns an image of the frame the last step rendered, and `save_shot(name)`
writes it as a PNG. A shot does not advance the game. It waits for render pipelines that
are still compiling, so it shows everything the frame draws. Shaders that have not loaded
yet arrive only with the next step, so a shot in the first frame or two may still miss
what they draw.

Screenshots the game takes of its primary window read the offscreen image and reach the
game as usual.

## Files and the report

Files go to `target/birdwatch/<test name>`, or `target/birdwatch/run` outside a test.
Further drivers in the same test get `-2`, `-3` and so on. `DriverBuilder::out` picks
another folder.

Dropping the driver writes `report.json` into that folder. It opens with a `summary`:

| Field | Meaning |
|---|---|
| `result` | `ok`, `error` when a call returned an error, `panicked` when the test panicked, or `watchdog` |
| `frames` | Steps taken |
| `failed_call` | The last call that returned an error, with its frame and error |
| `files` | Files the driver wrote |

`calls` lists every driver call with the frame it started on, and `step_ms` holds the
wall time of every step in milliseconds.

## The watchdog

A step that never finishes cannot be recovered inside the process. After 60 s without a
finished step, the watchdog writes the report, naming the hung call, and aborts the
process. That also ends the other tests in the same binary. `DriverBuilder::watchdog`
sets another limit.

## Logging

Bevy can set the global logger once per process. The first driven app keeps its
`LogPlugin`, and later apps log through it.

## Cargo features

| Feature | Default | Effect |
|---|---|---|
| `winit` | yes | `headless` removes the OS window. winit needs a platform backend, such as Bevy's `x11` or `wayland` feature, which a windowed game already enables. |
| `ui` | yes | Bevy's UI keeps drawing through the camera it would have used. |
| `gilrs` | yes | Gamepads plugged into the machine do not reach driven runs. |

## Run without a display

Driven runs need a GPU adapter but no display. On a machine without a GPU, Mesa's
lavapipe software Vulkan driver works:

```sh
sudo apt-get install mesa-vulkan-drivers
VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json) cargo test
```

Debian-based distributions name the driver file after the architecture, such as
`lvp_icd.x86_64.json`. The repository's CI runs the example game's tests this way.

## The example game

`meadow` is a small game that uses every part of the crate. Its tests in
`meadow/tests` show the API in use. Run it in a window with `cargo run -p meadow`, and its
tests with `cargo test -p meadow --features dev`. The `dev` feature links Bevy
dynamically for fast rebuilds.

## Work on the crate

The repository links with [mold](https://github.com/rui314/mold) on Linux, set in
`.cargo/config.toml`, since Bevy's debug binaries link slowly otherwise. Install mold or
remove that file locally. The tests run each driven app on the GPU and start child
processes of the test binary for the logger, clean-exit and watchdog checks.

## License

Licensed under either the [MIT license](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE), at your option.
