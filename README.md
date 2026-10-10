# bevy_birdwatch

Drive a Bevy game one frame at a time without a window. Tests and agents step the game,
read and change its world with the game's own types, and take shots of what it shows.
Every run leaves a report of what happened.

It targets Bevy 0.19 and follows the latest Bevy release only.

## Set up a game for driven runs

A driven run needs the game's default plugins changed: no OS window, no pipelined
rendering, no sound, and cameras that draw into an offscreen image instead of the window. Build the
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

`save_burst(name, every, count, crop)` takes `count` shots `every` steps apart and tiles
them into one PNG, to read an animation at a glance. With `crop: Some((width, height))`,
each shot keeps only its centre.

Screenshots the game takes of its primary window read the offscreen image and reach the
game as usual.

## Find entities

A game labels entities a test should find with a `TestId`:

```rust
commands.spawn((Button, TestId::new("play"), children![Text::new("PLAY")]));
```

A `Select` describes which entities an action targets:

| Selector | Matches |
|---|---|
| `Select::id("play")` | Entities whose `TestId` reads `play` |
| `Select::name("Robin")` | Entities whose Bevy `Name` reads `Robin` |
| `Select::text("OK")` | Visible UI text nodes reading exactly `OK`. Text clipped or scrolled out of its node still counts as visible. |
| `Select::with::<Bird>()` | Entities with the `Bird` component |
| `.within(Select::id("dialog"))` | Only matches inside that one entity's subtree |
| `.nth(2)` | Only the third match, in entity order, which repeats on every run of a game that spawns the same entities |

An `Entity` converts into a selector too. `find(selector)` returns the one matching entity,
and `find_all(selector)` returns every match. A selector that matches nothing, or several
entities where one is needed, fails with an error listing the candidates: their test id,
name, text (a button's label), and where they show.

## Point and click

Pointer actions go through Bevy's pointer input and picking, so hover, press, click,
drag, and drop observers fire as they would under a mouse.

```rust
bw.click(Select::id("play"))?;
bw.click(Select::text("OK").within(Select::id("quit-dialog")))?;
bw.drag(Select::id("feather"), Select::id("basket"))?;
bw.scroll(Select::id("journal-list"), Vec2::new(0.0, -120.0))?;
bw.click_at(Vec2::new(640.0, 360.0))?;
bw.point_at(Select::name("Robin"))?;   // hover, and aim, without a click
```

A click takes three steps: move, press, and release. A drag takes seven, a scroll two, and
`point_at` one. Every pointer move also sets the window's cursor position and sends Bevy's
`CursorMoved`, so a game that aims at the cursor aims where the pointer is. The cursor
stays where the last action left it, as a real mouse's does.
A UI node is clicked at its centre, and a world entity where the camera that draws it
shows it. Sprites receive clicks only with Bevy's `Pickable` component. A scroll reaches
both picking, as `Pointer<Scroll>`, and Bevy's mouse input, as a `MouseWheel` message.
Bevy's UI does not scroll on wheel input by itself, so the game's handling decides what
moves.

## Keyboard, mouse, and gamepads

Raw device input goes through device handles. Each handle's methods return the driver, so
steps chain after them.

```rust
bw.keyboard().press(KeyCode::Escape)?.step(1)?.keyboard().release(KeyCode::Escape)?;
bw.keyboard().hold(KeyCode::KeyD, 30)?;   // down for exactly 30 steps
bw.keyboard().type_text("Wren")?;         // one step per character, into the focused text field
bw.mouse().hold(MouseButton::Left, 30)?;  // where the pointer is
```

Keys arrive as Bevy's own `KeyboardInput` messages, so `ButtonInput<KeyCode>`,
`ButtonInput<Key>`, input focus, and text fields see them as they would from a keyboard.
`hold(key, n)` takes `n` steps, and the release reaches the game on the step after.
`type_text` sends each character with its text, which Bevy's `EditableText` needs. Letters
and digits carry their keys, a space the space bar, a newline Enter, and a tab Tab. An
uppercase letter comes without a Shift press. Keys need no window, so a server app takes
them too.

Mouse buttons arrive as Bevy's own `MouseButtonInput` messages, so
`ButtonInput<MouseButton>` sees them. Clicks and drags press the left button there too, as
a real mouse does. With the `picking` feature, the mouse handle's buttons also reach
picking at the pointer, once a pointer action has placed it.

Gamepads are virtual. Games see them as ordinary Bevy gamepads, while `headless` keeps
gamepads plugged into the machine out:

```rust
let pad = bw.connect_gamepad()?;                       // takes one step
bw.gamepad(pad).set_axis(GamepadAxis::LeftStickX, 1.0)?;
bw.gamepad(pad).press(GamepadButton::South)?.step(1)?;
bw.gamepad(pad).disconnect()?;
```

Button and axis changes reach the game on the next step, through the gamepad's dead
zone settings.

## Record

```rust
bw.start_recording("walk")?;
bw.keyboard().hold(KeyCode::KeyD, 60)?;
let files = bw.stop_recording()?;   // walk.png, and walk.mp4 with the `av1` feature
```

Every step between the start and the stop keeps a shot of the frame it rendered, so a
recording has one frame per step and plays at the rate the frame time gives, 60 frames a
second by default. A frame that rendered while a render pipeline it needed was compiling
is shot again once the pipelines are ready. Frames stream to a scratch file, so long
recordings do not grow memory. A driver that drops mid-recording still writes it.

By default the recording is an animated PNG, which keeps every pixel exact and opens in
browsers.
The `av1` feature adds AV1 video in an MP4, encoded with `rav1e` and muxed with `muxide`,
both pure Rust. With real game art the animated PNG runs to hundreds of MB for some
seconds, so a driver can record MP4 only:

```rust
let mut bw = Driver::builder(app).recording_formats([RecordingFormat::Mp4]).build()?;
```

Every recording of that driver then writes only `<name>.mp4`. A driver needs at least one
format.

### Sound

A driven run opens no audio device. With the `audio` feature, birdwatch plays the run's
sounds itself and mixes exactly one frame time of them per step, so a recording keeps the
sound in step with its frames on any machine. `RecordingFormat::Wav`, a default with
`audio`, writes `<name>.wav`, 16-bit stereo at 48 kHz. The `opus` feature also puts the
sound into the MP4 as an Opus track, encoded in pure Rust with `rusty-opus`. A stitched
lockstep recording carries its first view's sound.

Bevy's `AudioSource` and `Pitch` play out of the box. A game that adds its own sound type
registers it with `add_recorded_audio_source` where `AudioPlugin` is absent, since
`add_audio_source` needs Bevy's device:

```rust
if app.is_plugin_added::<AudioPlugin>() {
    app.add_audio_source::<Music>();
} else {
    app.add_recorded_audio_source::<Music>();
}
```

Each playing sound gets a `RecordedAudioSink`, which implements Bevy's
`AudioSinkPlayback`, so game code that sets a sound's speed, volume, or pause through
that trait works in both. Seeking and spatial sound are not supported, and a looping
sound restarts on the step after it ends. The Opus track can start a few milliseconds
early, by the encoder's lookahead. The WAV is exact. Recording costs about 2.5 ms per 720p frame, and encoding about a second
per second of video for each format, once the encoders are optimised.

Unoptimised, AV1 encoding takes seconds per frame. A game that records in its tests sets
these in its workspace's root `Cargo.toml`:

```toml
[profile.dev.package.bevy_birdwatch]
opt-level = 3
[profile.dev.package.png]
opt-level = 3
[profile.dev.package.fdeflate]
opt-level = 3
[profile.dev.package.miniz_oxide]
opt-level = 3
[profile.dev.package.crc32fast]
opt-level = 3
# With the av1 feature:
[profile.dev.package.rav1e]
opt-level = 3
[profile.dev.package.v_frame]
opt-level = 3
[profile.dev.package.av-scenechange]
opt-level = 3
[profile.dev.package.bitstream-io]
opt-level = 3
[profile.dev.package.itertools]
opt-level = 3
[profile.dev.package.arrayvec]
opt-level = 3
[profile.dev.package.aligned-vec]
opt-level = 3
[profile.dev.package.muxide]
opt-level = 3
```

An agent cannot watch a video. For agents, single shots and the report carry what a run
showed. Recordings are for people reviewing a run.

## Networked games

A driver also takes an app without Bevy's renderer, such as a server built on
`MinimalPlugins`. It steps, reads its world, and writes its report as any driver does, and
its shots fail with `DriveError::NoRenderer`.

`Lockstep` steps several drivers together. Each step advances every driver one frame, in
the order given, so a server given first runs each frame before its clients:

```rust
let address = free_udp_address()?;
let mut game = Lockstep::new([server(address)?, client(address)?, client(address)?]);
game.step(60)?;
game.step_until(600, |drivers| drivers[1].world().resource::<Session>().joined)?;
game.driver(1).click(Select::id("ready"))?;
```

Indexing, such as `game[1].world()`, reads a driver. `game.driver(1)` lends one out for
input, shots, and any call that steps, and every frame it steps advances every driver in
order. The three steps of that click step the server and the other client too, so no
player falls behind.

`game.start_recording(name)` records every driver with a renderer from the same frame,
and `game.stop_recording()` stitches them into one video in the first driver's folder: the
views side by side for two, in a grid for more, with a thin line between them. A driver
without a renderer, such as a dedicated server, is left out. Name drivers with
`Driver::builder(app).name("host")` to label their views: once any driver has a name,
each view gets a bar above it with its name, drawn in a public-domain 8×8 bitmap font.

`free_udp_address()` returns a loopback address with a port no socket held when it
returned. Each driver of a lockstep keeps its own folder and report, and records a
lockstep step as one call, such as `lockstep step(60)`. A loan is one call,
`lockstep driver(1)`, in the other drivers' reports.

A driver steps as fast as the machine allows, so game time and wall time drift apart.
Game code that reads the wall clock, such as a network library's simulated latency or
its round-trip measurement, then sees a different game in every run. A paced driver
sleeps after each step until wall time catches up with the game time it has stepped:

```rust
let server = Driver::builder(server_app).paced().build()?;
```

One paced driver paces a whole lockstep. Pacing cannot speed up a machine that steps
slower than real time, such as while recording on a software renderer.

A link simulates a poor network in frames rather than wall time, so a delay means the
same game time on any machine. It relays UDP, and TCP with `.tcp()`, on a loopback port
in front of the server, and the lockstep pumps it at the start of each frame and after
every driver's step:

```rust
let link = Link::to(server_address).tcp().delay(3).jitter(1).loss(0.03).seed(7).bind()?;
let joining = link.address(); // clients connect here instead of the server
let mut game = Lockstep::new([server(server_address)?, client(joining)?]).with_link(link);
```

What a driver sends during frame F reaches the other side's step in frame F + delay.
Jitter varies each delay by up to its frames either way. A lost UDP datagram is dropped,
and a lost TCP chunk stalls, with everything behind it, for `stall` frames, as a
retransmission would. The seed makes the same traffic see the same losses and delays.
WebSocket rides on TCP and QUIC on UDP. A protocol that checks the address its clients
dialled, such as netcode's connect token, must accept the link's address too. Traffic
that never passes through a local socket, such as WebRTC's peer paths or an in-memory
transport, cannot be linked.

## Probes

A probe is a named reading of game state as text, which a game registers for the report:

```rust
use bevy_birdwatch::AddProbe;

app.add_probe("screen", |world| {
    world.get_resource::<State<Screen>>().map_or_else(String::new, |s| format!("{:?}", s.get()))
});
```

The driver reads every probe when it is built and after every step, and the report records
each change of a value with its frame. `Driver::probe(name)` reads a probe now, and an
unknown name fails with the names the app registered. A probe runs every step, so it must
be cheap. It can run before the resources it reads exist, so it must not panic then.
Typed Rust tests read the world directly. Probes are for the report, and for agents reading
it.

## Files and the report

Files go to `target/birdwatch/<test name>`, or `target/birdwatch/run` outside a test.
Further drivers in the same test get `-2`, `-3` and so on. `DriverBuilder::out` picks
another folder.

Dropping the driver writes `report.json` into that folder. It opens with a `summary`:

| Field | Meaning |
|---|---|
| `result` | `ok`, `error` when a call returned an error, `panicked` when the test panicked, or `watchdog` |
| `frames` | Steps taken |
| `step_ms` | The steps' wall times in milliseconds: `mean`, `median`, `p95`, `p99`, and `max` |
| `failed_call` | The last call that returned an error, with its frame and error |
| `files` | Files the driver wrote, including `failure.png`: the frame as it stood when a call last failed, or when the test panicked |

`probes` lists every change of a probe's value with its frame. `calls` lists every driver
call with the frame it started on, and in `resolved` what its
selectors resolved to: the entity found, and for pointer actions the position. `step_ms`
holds the wall time of every step in milliseconds, including keeping its frame while
recording, and `stalls` lists each step that took three frame times or longer, 50 ms at
60 frames a second, with its frame.

## Drive a running game from the command line

Agents act through one shell command at a time. The `birdwatch` command line drives a
game that serves itself under a driver, one command per call, with no test to compile.
The game opts in with the `serve` feature and a few lines in its `main`:

```rust
if std::env::args().any(|arg| arg == "--birdwatch") {
    bevy_birdwatch::serve(my_game::app(headless(DefaultPlugins.build())));
}
```

Install the command line with `cargo install --path cli`, then:

```text
birdwatch start -- cargo run -p my_game -- --birdwatch   # returns once the game serves
birdwatch probes                                         # every probe's value
birdwatch wait screen=Menu                               # steps until a probe reads a value
birdwatch step 30
birdwatch shot menu                                      # prints the PNG's path
birdwatch stop                                           # the game writes its report
```

To act on the game, `ui` prints the visible UI as a tree of test ids, names, and text,
each with where it shows, so an agent reads the screen as text before it clicks:

```text
birdwatch ui                                 # id:play @ 640,335 220x56 / text:"PLAY" ...
birdwatch click text:PLAY                    # or id:play, name:Robin, 640,360
birdwatch click "text:OK in id:dialog"       # OK inside the dialog; nth:2 takes the third match
birdwatch drag id:feather id:basket
birdwatch scroll id:journal-list 120
birdwatch key D --frames 30                  # KeyCode names, or D, Space, Shift, Esc ...
birdwatch key W --down                       # held until `key W --up`
birdwatch mouse left --frames 2
birdwatch type "Robin"
birdwatch burst walk 10 6 --crop 640x360     # six shots ten frames apart, tiled
birdwatch record clip                        # ... steps ... then `birdwatch record stop`
```

A script runs these commands from a file, one per line as typed after `birdwatch`, with
`#` comments and shell quoting. With a game command after `--`, `run` starts the game,
runs the script, and stops the game, also after a failure, which it reports with the
line that failed:

```text
# menu.bw
wait screen=Menu
wait text:PLAY                               # the button a frame or more after the screen
click text:PLAY
shot round
```

```text
birdwatch run menu.bw -- cargo run -p my_game -- --birdwatch
```

The game advances only while a command steps it. Its session folder,
`target/birdwatch/sessions/default` unless `--session` names another, holds its log,
shots, and report. Each command prints a few lines, or the game's answer as JSON with
`--json`. It exits with 0 when it did what it asked, 2 when it failed, and 3 when no game
serves the session or the game went away, as when its watchdog ended a hung step.

The command line and the game talk JSON lines over loopback TCP. The JSON Schemas of
requests, responses, and the session file are in `protocol/schema/`.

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
| `ui` | yes | Bevy's UI keeps drawing through the camera it would have used, and selectors find UI text and point at UI nodes. |
| `picking` | yes | Clicks, drags, and scrolls. |
| `gamepad` | yes | Virtual gamepads. |
| `gilrs` | yes | Gamepads plugged into the machine do not reach driven runs. Enables `gamepad`. |
| `audio` | yes | Driven runs open no audio device. Their sound plays through birdwatch's mixer, which recordings keep as a WAV. A game that adds its own sound type registers it with `add_recorded_audio_source` where `AudioPlugin` is absent. |
| `serve` | no | `serve`, which lets the `birdwatch` command line drive a running game. |
| `av1` | no | Recordings also as AV1 video in an MP4. |
| `opus` | no | The MP4 also carries the run's sound as an Opus track. Enables `av1` and `audio`. |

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
