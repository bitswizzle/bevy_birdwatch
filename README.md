<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/bitswizzle/bevy_birdwatch/main/docs/branding/logo-dark.svg">
    <img src="https://raw.githubusercontent.com/bitswizzle/bevy_birdwatch/main/docs/branding/logo.svg" alt="bevy_birdwatch" width="600" height="200">
  </picture>
  <p>Drive a Bevy game one frame at a time without a window.</p>
  <p>
    <a href="https://github.com/bitswizzle/bevy_birdwatch#license"><img src="https://img.shields.io/badge/license-MIT%2FApache-blue.svg" alt="License: MIT or Apache 2.0"></a>
    <a href="https://crates.io/crates/bevy_birdwatch"><img src="https://img.shields.io/crates/v/bevy_birdwatch.svg" alt="crates.io"></a>
    <a href="https://docs.rs/bevy_birdwatch"><img src="https://docs.rs/bevy_birdwatch/badge.svg" alt="docs.rs"></a>
    <a href="https://github.com/bitswizzle/bevy_birdwatch/actions/workflows/ci.yml"><img src="https://github.com/bitswizzle/bevy_birdwatch/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
    <a href="https://github.com/bitswizzle/bevy_birdwatch#install"><img src="https://img.shields.io/badge/Bevy%20tracking-released%20version-lightblue" alt="Bevy tracking: released version"></a>
  </p>
  <h5>
    <a href="#install">Install</a> &middot;
    <a href="#quick-start">Quick start</a> &middot;
    <a href="#drive-a-game">Drive a game</a> &middot;
    <a href="#record">Record</a> &middot;
    <a href="#networked-games">Networked games</a> &middot;
    <a href="#probes-and-the-report">Report</a> &middot;
    <a href="#command-line">Command line</a> &middot;
    <a href="#reference">Reference</a>
  </h5>
</div>

> [!WARNING]
> bevy_birdwatch is young and still unstable. Expect breaking changes in its API, script
> format, report, and command line with every minor release until 1.0.

Tests and agents step a Bevy game, read and change its world with the game's own types,
and take shots of what it shows. Every run leaves a report of what happened.

## Install

bevy_birdwatch targets Bevy 0.20 and follows only the latest Bevy release. Add it to the
game's `Cargo.toml`:

```toml
[dev-dependencies]
bevy_birdwatch = "0.1"
```

Until 1.0, a release that breaks the API raises the minor version, such as 0.1 to 0.2.
[CHANGELOG.md](https://github.com/bitswizzle/bevy_birdwatch/blob/main/CHANGELOG.md) lists
what each release changed.

A game that serves itself to the [command line](#command-line) calls birdwatch from its
`main`, so it lists the crate under `[dependencies]` with the `serve` feature.
[Cargo features](#cargo-features) lists what each feature adds.

## Quick start

A driven run needs different default plugins: no OS window, no pipelined rendering, no
audio device, render pipelines that compile before the frame that needs them draws, and
cameras that draw into an offscreen image instead of the window. Build
the game's app from a plugin group, so a test can hand it changed plugins:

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

A test passes `headless(DefaultPlugins.build(), default())` and drives the result. The
second argument is the game's `RenderPlugin`, `RenderPlugin::default()` for a game that
sets none. `headless` puts it in place with synchronous pipeline compilation turned on.
A plugin group cannot be read, so a `RenderPlugin` set in the group would lose the game's
own settings, such as its wgpu backends:

```rust
use bevy::prelude::*;
use bevy_birdwatch::{headless, DriveError, Driver, ShotOptions};

#[test]
fn the_round_starts() -> Result<(), DriveError> {
    let mut bw = Driver::new(my_game::app(headless(DefaultPlugins.build(), default())))?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.step_until(60, |world| *world.resource::<State<Screen>>().get() == Screen::Playing)?;
    bw.save_shot("round", ShotOptions::default())?;
    Ok(())
}
```

`headless` keeps the game's own window size, so shots have the window's resolution. A
test picks another size, and the scale factor of the screen to emulate, on the driver:

```rust
let mut bw = Driver::builder(my_game::app(headless(DefaultPlugins.build(), default())))
    .window(640, 360)   // logical pixels, which the game's `Window` reads
    .scale_factor(2.0)  // a HiDPI screen: UI and text lay out as on it
    .build()?;          // shots are 1280x720
```

Shots are the window's physical pixels, its logical size times the scale factor. A
`scale_factor_override` the game sets on its window wins over the emulated screen's, as it
does on a real screen. The size and scale factor are fixed when the driver is built: a game
that resizes its window or changes its scale factor later, even in `Startup`, keeps the
image it had. `CursorMoved` and the fingers keep that image's scale factor, and the
window's cursor takes a shot's pixel as its physical position, which `cursor_position`
divides by the window's own factor.

`meadow` is a small example game that uses every part of the crate, and its tests in
`crates/meadow/tests` show the API in use. Run it in a window with `cargo run -p meadow --features dev`,
and its tests with `cargo test -p meadow --features dev`. The `dev` feature links Bevy dynamically
for fast rebuilds. `sunlit` is a small 3D scene whose sun casts shadows, run the same way
with `-p sunlit`. A machine without a display or GPU needs a
[software renderer](#run-without-a-display).

## Drive a game

### Step the game

`Driver::step(n)` advances exactly `n` frames. Each step advances game time by the frame
time, which is 1/60 s unless you build the driver with another:

```rust
let mut bw = Driver::builder(app).frame_time(Duration::from_secs_f64(1.0 / 30.0)).build()?;
```

Game time no longer follows the wall clock, so a run behaves the same on fast and slow
machines. A frame time longer than `Time<Virtual>`'s `max_delta`, 250 ms unless the game
sets another, still advances game time by the whole frame, since the driver raises
`max_delta` to the frame time. Pause and relative speed scale game time as they do in
Bevy. A frame time of zero runs every schedule on each step with game time frozen.
`set_frame_time` changes the frame time from the next step on, such as to 1 ms to look
at a quick animation step by step. Steps stay steps, so a slowed game takes more of them
to get anywhere, and a recording running plays the slowed steps in slow motion, as
[Record](#record) describes.
`step_until(max_frames, condition)` steps until a condition over the world holds and
returns how many steps it took. When it gives up, its `DriveError::NeverHeld` names
the line it was called on. A helper that waits for its callers marks itself
`#[track_caller]`, so the error names the caller's line instead of the helper's.

Every call that can fail returns `Result<_, DriveError>`. A step fails when the game asks
to exit.

### Take shots

`shot()` returns an image of the frame the last step rendered, and
`save_shot(name, options)` writes it as a PNG. A shot reads that frame back from the
offscreen image. It does not render again or advance the game, so the game sees nothing
of it, and changes made through `world_mut()` show only after the next step. A shot before
the first step fails, since nothing has rendered yet.

A step draws with every render pipeline its frame needs: driven runs compile pipelines
synchronously, and a step waits for the shader files the frame before it lacked. A frame
lacks a pipeline when its shader file had not loaded yet, or when the shader failed to
compile. Bevy does not say which pipelines a frame used, so a shader that failed counts
against every later frame. Bevy's own shaders load during the first step, so the first
frame lacks most of them, and from the second frame on the game's shaders are there too,
since Bevy starts loading a material's shader when the app is built.

A shot of a frame that lacked a pipeline fails with `DriveError::Undrawn`, which names how
many pipelines still waited and why each shader that failed to compile failed, as Bevy's
shader compiler says. `step_until_drawn(max_frames)` steps until the last frame had every
pipeline it needed. It fails at once, with the same error, when a shader failed to compile,
since no later frame can draw it:

```rust
let mut bw = Driver::new(my_game::app(headless(DefaultPlugins.build(), default())))?;
bw.step_until_drawn(600)?; // two steps: Bevy's shaders arrive during the first
let shot = bw.shot()?;
```

`ShotOptions::default().undrawn()` takes the shot anyway, with a warning in the log, such
as to see what a broken shader leaves out. Recordings keep every frame as it drew, and
`failure.png` shows the frame as it stood.

A game that loads a shader file while it runs, rather than when it is built, can draw a
frame without it. Loading it with the game, or holding back what uses it until
`AssetServer::is_loaded_with_dependencies` says so, keeps it out of every frame, as it
keeps the pop-in out of a windowed run.

`save_burst(name, every, count, options)` takes `count` shots `every` steps apart and
tiles them into one PNG, so you can read an animation at a glance.

`ShotOptions` crop a shot and then enlarge it, so a few pixels, such as a door's seam or a
sprite's outline, can be read at a glance. `ShotOptions::default()` keeps the whole shot.
Crops are in pixels of a shot, the same pixels a pointer action's position names. A region
that reaches past the shot fails, and a centre crop keeps the whole shot along a side
where it asks for more. Enlarging makes each pixel a block of that size, so pixel art
stays crisp, up to 16384 pixels on a side:

```rust
let door = ShotOptions::default().crop(Crop::region(310, 495, 100, 170)).scale(3);
bw.save_shot("door", door)?;                       // 300x510, each pixel a 3x3 block
bw.save_burst("open", 5, 6, door)?;                // six such tiles
let centre = ShotOptions::default().crop(Crop::Centre(UVec2::new(640, 360)));
bw.save_burst("walk", 10, 6, centre)?;             // each shot's centre
```

### Compare shots

`diff::compare(a, b, tolerance)` finds which pixels differ between two shots of one size,
so a test can check that an action changed only what it should. It returns how many
differ, the box around them, and the second shot dimmed to grey with every differing pixel
in magenta. A pixel differs when any RGBA channel differs by more than `tolerance`, so 0
asks for an exact match. `diff::image` is the `image` release the shots load with:

```rust
use bevy_birdwatch::diff;

let before = diff::image::open(bw.save_shot("before", ShotOptions::default())?).unwrap().to_rgba8();
bw.keyboard().hold(KeyCode::KeyD, 10)?;
let after = diff::image::open(bw.save_shot("after", ShotOptions::default())?).unwrap().to_rgba8();
let found = diff::compare(&before, &after, 0).unwrap();
println!("{} pixels differ in {:?}", found.count, found.bounds);
found.marked.save("marked.png").unwrap();
```

The comparison lives in the `birdwatch-diff` crate, which `birdwatch diff` uses too.

### Read pixels

`pixel(x, y)` returns the colour of one pixel of a shot of the current frame, as 8-bit
sRGB RGBA, the values a saved PNG holds. `measure(options)` returns the colours of a shot,
cropped as the options say: each channel's mean, spread (standard deviation), lowest and
highest value. A test checks a region's colour, or how strong a texture shows, without
reading every pixel:

```rust
let [r, g, b, _] = bw.pixel(460, 320)?;
assert!(b > r, "the pond is not blue: {r} {g} {b}");
let pond = bw.measure(ShotOptions::default().crop(Crop::region(420, 300, 80, 40)))?;
assert!(pond.spread.iter().all(|&s| s < 1.0), "the pond is not one flat colour");
```

`diff::measure` measures any image, such as a shot loaded from a PNG.

Screenshots that the game takes of its primary window read the offscreen image and reach
the game as usual.

### Find entities

A game labels entities that a test should find with a `TestId`:

```rust
use bevy::ui_widgets::Button;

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
| `.nth(2)` | Only the third match, in entity order. The order repeats on every run of a game that spawns the same entities. |

An `Entity` also converts into a selector. `find(selector)` returns the one matching
entity, and `find_all(selector)` returns every match. A selector fails when it matches
nothing, or several entities where one is needed. The error lists each candidate's test
id, name, text, and where it shows. A button's text is its label.

### Point and click

Pointer actions go through Bevy's pointer input and picking, so hover, press, click, drag,
and drop observers fire as they would under a mouse.

```rust
bw.click(Select::id("play"))?;
bw.click(Select::text("OK").within(Select::id("quit-dialog")))?;
bw.drag(Select::id("feather"), Select::id("basket"))?;
bw.scroll(Select::id("journal-list"), Vec2::new(0.0, -120.0))?;   // wheel down
bw.click(Vec2::new(640.0, 360.0))?;   // a position, in pixels of a shot
bw.point_at(Select::name("Robin"))?;   // hover, and aim, without a click
```

Every pointer action takes a selector, an `Entity`, or a position in pixels of a shot, from
its top left. These are physical pixels whatever the scale factor, so a position read off a
shot is the one to click. A click takes three steps: move, press, and release. A drag takes seven steps, a scroll
two, and `point_at` one.

Every pointer move also sets the window's cursor position and sends Bevy's `CursorMoved`,
so a game that aims at the cursor aims where the pointer is. The cursor stays where the
last action left it, as a real mouse's does.

The driver clicks a UI node at its centre. It clicks a world entity where the camera that
draws the entity shows it. It skips inactive cameras, as Bevy's picking does. Sprites
receive clicks only with Bevy's `Pickable` component.

A scroll reaches picking as `PointerScroll` and Bevy's mouse input as a `MouseWheel`
message. Bevy's UI does not scroll on wheel input by itself, so the game's own handling
decides what moves.

### Keyboard, mouse, touch, and gamepads

Raw device input goes through device handles. Each handle's methods return the driver, so
steps chain after them.

```rust
bw.keyboard().press(KeyCode::Escape)?.step(1)?.keyboard().release(KeyCode::Escape)?;
bw.keyboard().hold(KeyCode::KeyD, 30)?;   // down for exactly 30 steps
bw.keyboard().type_text("Wren")?;         // one step per character, into the focused text field
bw.mouse().hold(MouseButton::Left, 30)?;  // where the pointer is
bw.touch(0).down(Vec2::new(200.0, 600.0))?.touch(1).down(Select::id("fire"))?.step(1)?;
bw.touch(0).move_to(Vec2::new(260.0, 600.0))?.step(1)?.touch(0).up()?;
bw.tap(Select::id("play"))?;                                    // down and up, two steps
bw.swipe(Vec2::new(100.0, 100.0), Vec2::new(400.0, 100.0), 4)?; // four moves, six steps
```

Keys arrive as Bevy's own `KeyboardInput` messages, so `ButtonInput<KeyCode>`,
`ButtonInput<Key>`, input focus, and text fields see them as they would from a keyboard.
Each key carries the logical key and text a US layout gives it without modifiers, and the
keypad types digits as with NumLock on. Keys whose meaning depends on another layout, such
as `IntlBackslash` and `Lang1`, and the few keys Bevy's `Key` has no name for arrive as an
unidentified logical key.
`hold(key, n)` takes `n` steps, and the release reaches the game on the following step.
Keys need no window, so a server app takes them too.

`type_text` sends each character with its text, which Bevy's `TextInput` needs. Letters
and digits carry their keys. A space carries the space bar, a newline Enter, and a tab Tab.
An uppercase letter arrives without a Shift press.

Mouse buttons arrive as Bevy's own `MouseButtonInput` messages, so
`ButtonInput<MouseButton>` sees them. Clicks and drags press the left button there too, as
a real mouse does. With the `picking` feature, the mouse handle's buttons also reach
picking at the pointer once a pointer action has placed it.

Touches arrive as Bevy's own `TouchInput` messages, so `Touches` sees every finger that is
down, each under its id. `touch(id)` is one finger: `down` and `move_to` take the targets
pointer actions take, and each finger call takes no step. A finger goes down once before it
moves or lifts. `tap` and `swipe` use the lowest free id, so a finger held elsewhere stays
down. With the `picking` feature, each finger is also picking's touch pointer of its id, so
a tap presses and clicks what is under it and a swipe drags and drops, as a click and a
drag do. Picking retires a lifted finger's pointer at the end of the next step, and the
driver does when the game has turned touch off, so its id is free again only after that
step: `down` on it fails with `DriveError::FingerLifting` until then. A finger lifted after the game turned touch off in picking's `PointerInputSettings`
cancels its pointer's press, so it clicks nothing. Touch moves neither the window's cursor
nor the mouse pointer.

Gamepads are virtual. Games see them as ordinary Bevy gamepads, and `headless` keeps
gamepads plugged into the machine out:

```rust
let pad = bw.connect_gamepad()?;                       // takes one step
bw.gamepad(pad).set_axis(GamepadAxis::LeftStickX, 1.0)?;
bw.gamepad(pad).press(GamepadButton::South)?.step(1)?;
bw.gamepad(pad).disconnect()?;
```

Button and axis changes reach the game on the next step, through the gamepad's dead zone
settings.

## Record

```rust
bw.start_recording("walk")?;
bw.keyboard().hold(KeyCode::KeyD, 60)?;
let files = bw.stop_recording()?;   // walk.png, and walk.mp4 with the `av1` feature
```

Between the start and the stop, every step keeps a shot of the frame it rendered. A
recording therefore has one frame per step and plays at the rate the frame time gives, 60
frames a second by default. A recording keeps the frame time it started with, so after
`set_frame_time` slows the game, the slowed steps play in slow motion, and their sound is
stretched to match, its pitch lowered as on a slowed tape. Each frame is kept as it drew, so a recording that starts
with the run shows a first frame without Bevy's shaders. Frames and sound stream to
scratch files in the driver's folder, so long recordings do not grow memory. A driver
that drops mid-recording still writes the recording.

Recordings have these limits:

- A recording with a picture format needs a renderer. A recording that writes only the
  WAV keeps no frames and needs no renderer, but its app must play sound through
  birdwatch: the `audio` feature, and an app built with `headless` from plugins that hold
  Bevy's `AudioPlugin`. A dedicated server on `MinimalPlugins` adds `AssetPlugin` and
  `AudioPlugin` for that. Without that sound, `start_recording` fails with
  `DriveError::NoSound`.
- The animated PNG shows each frame for the closest fraction of two 16-bit numbers, such
  as 2/15 s for a frame time of 1/7.5 s, and at most 65,535 s, so a longer frame time
  plays faster there. The MP4 keeps game time exactly over the recording, but `muxide`
  counts time in ticks of a 90 kHz clock, so its frame durations can alternate by one
  tick, 11 µs: steps of 11.114 ms play as 11.111 and 11.122 ms.
- The video track of an MP4 of a single frame lasts one tick of its 90 kHz clock, 11 µs,
  because `muxide` gives the last frame the duration of the frame before it (#110). Its
  sound track and the file keep the frame time, and the animated PNG holds the frame for
  its frame time.
- A recording started at a frame time of zero plays each step for 1 ms, its sound too.
- Writing an MP4 holds it in memory compressed: `muxide` keeps every frame and sound
  packet until it finishes the file, and the `opus` feature encodes the whole Opus track
  before muxing starts. The sound alone takes about 1 MB per minute at 128 kbit/s.
- `save_burst` holds every shot in memory until it tiles them, about 3.7 MB per 720p
  shot.

Recordings are for people reviewing a run. An agent cannot watch a video, so single shots
and the report carry what a run showed.

### Formats

By default a recording is an animated PNG, which keeps every pixel exact and opens in
browsers. The `av1` feature adds AV1 video in an MP4, encoded with `rav1e` and muxed with
`muxide`, both pure Rust. With real game art, a few seconds of animated PNG run to
hundreds of MB, so a driver can record MP4 only:

```rust
let mut bw = Driver::builder(app).recording_formats([RecordingFormat::Mp4]).build()?;
```

Every recording of that driver then writes only `<name>.mp4`. A driver needs at least one
format.

### Sound

A driven run opens no audio device. With the `audio` feature, birdwatch plays the run's
sounds itself and mixes exactly one frame time of them per step. A recording therefore
keeps its sound in step with its frames on any machine.

`RecordingFormat::Wav` is a default format with `audio` and writes `<name>.wav`, 16-bit
stereo at 48 kHz. The `opus` feature also puts the sound into the MP4 as an Opus track,
encoded in pure Rust with `rusty-opus`. A stitched lockstep recording carries its first
view's sound.

Bevy's `AudioSource` and `Pitch` play out of the box. A game that adds its own sound type
registers it with `add_recorded_audio_source` where `AudioPlugin` is absent, because
`add_audio_source` needs Bevy's audio device:

```rust
if app.is_plugin_added::<AudioPlugin>() {
    app.add_audio_source::<Music>();
} else {
    app.add_recorded_audio_source::<Music>();
}
```

Each playing sound gets a `RecordedAudioSink`, which implements Bevy's
`AudioSinkPlayback`. Game code that sets a sound's speed, volume, or pause through that
trait therefore works with and without `AudioPlugin`. Recorded sound has these limits:

- Seeking and spatial sound are not supported.
- A looping sound restarts on the step after it ends.
- The Opus track can start a few milliseconds early, by the encoder's lookahead. The WAV
  is exact.

### Build settings

Recording costs about 2.5 ms per 720p frame. Encoding takes about a second per second of
video for each format, once the encoders are optimised. Unoptimised, AV1 encoding takes
seconds per frame. A game that records in its tests sets these profiles in its
workspace's root `Cargo.toml`:

<details>
<summary>Optimised dev profiles for recording</summary>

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

</details>

## Networked games

A driver also takes an app without Bevy's renderer, such as a server built on
`MinimalPlugins`. That driver steps, reads its world, and writes its report like any other
driver. Its shots fail with `DriveError::NoRenderer`.

### Step drivers in lockstep

`Lockstep` steps several drivers together. Each step advances every driver one frame, in
the order given, so a server given first runs each frame before its clients:

```rust
let address = free_udp_address()?;
let mut game = Lockstep::new([server(address)?, client(address)?, client(address)?]);
game.step(60)?;
game.step_until(600, |drivers| drivers[1].world().resource::<Session>().joined)?;
game.driver(1).click(Select::id("ready"))?;
```

`free_udp_address()` returns a loopback address with a port that no socket held when it
returned.

Indexing, such as `game[1].world()`, reads a driver. `game.driver(1)` lends one out for
input, shots, and any call that steps. Every frame a lent driver steps advances every
driver in order. The three steps of the click above also step the server and the other
client, so no player falls behind.

Each driver in a lockstep keeps its own folder and report. Its report records a lockstep
step as one call, such as `lockstep step(60)`. A loan appears as one call,
`lockstep driver(1)`, in the other drivers' reports.

`game.start_recording(name)` records every driver with a renderer from the same frame.
`game.stop_recording()` stitches the views into one recording in the first driver's
folder: side by side for two drivers, or in a grid for more, with a thin line between
them. A driver without a renderer, such as a dedicated server, is left out. The
recording takes the first view's formats. When they write a picture, every view needs a
picture format of its own, or `start_recording` fails with `DriveError::ViewKeepsNoFrames`.

To label the views, name drivers with `Driver::builder(app).name("host")`. Once any driver
has a name, each view gets a bar above it with its name, drawn in a public-domain 8×8
bitmap font.

### Pace a driver

A driver steps as fast as the machine allows, so game time and wall time drift apart. Game
code that reads the wall clock then sees a different game in every run. A network
library's simulated latency and its round-trip measurement both read the wall clock. A
paced driver sleeps after each step until wall time catches up with the game time it has
stepped:

```rust
let server = Driver::builder(server_app).paced().build()?;
```

One paced driver paces a whole lockstep. Pacing cannot speed up a machine that steps
slower than real time, such as one that records on a software renderer.

### Simulate a poor network

A link simulates a poor network in frames rather than wall time, so a delay means the same
game time on any machine. The link relays UDP, and TCP with `.tcp()`, on a loopback port
in front of the server. The lockstep pumps the link at the start of each frame and after
every driver's step:

```rust
let link = Link::to(server_address).tcp().delay(3).jitter(1).loss(0.03).seed(7).bind()?;
let joining = link.address(); // clients connect here instead of the server
let mut game = Lockstep::new([server(server_address)?, client(joining)?]).with_link(link);
```

Traffic that a driver sends during frame F reaches the other side's step in frame
F + delay. Jitter varies each delay by up to its frames either way. A lost UDP datagram is
dropped. A lost TCP chunk stalls for `stall` frames, with everything behind it, as a
retransmission would. The seed makes the same traffic see the same losses and delays, as
long as the game and the operating system hand it to the link in the same order.

WebSocket runs over TCP and QUIC over UDP. A protocol that checks the address its clients
dialled, such as netcode's connect token, must accept the link's address too. A link
cannot carry traffic that never passes through a local socket, such as WebRTC's peer paths
or an in-memory transport.

## Probes and the report

### Probes

A probe is a named reading of game state as text. A game registers probes for the report:

```rust
use bevy_birdwatch::AddProbe;

app.add_probe("screen", |world| {
    world.get_resource::<State<Screen>>().map_or_else(String::new, |s| format!("{:?}", s.get()))
});
```

The driver reads every probe when it is built and after every step. The report records
each change of a value with its frame. `Driver::probe(name)` reads a probe now, and an
unknown name fails with the names the app registered.

A probe runs every step, so it must be cheap. It can run before the resources it reads
exist, so it must not panic then. Typed Rust tests read the world directly. Probes are for
the report and for agents that read it.

### The report

A driver writes its files to `target/birdwatch/<test name>`, or to `target/birdwatch/run`
outside a test. Further drivers in the same test get `-2`, `-3`, and so on.
`DriverBuilder::out` picks another folder.

Dropping the driver writes `report.json` into that folder. The report opens with a
`summary`:

| Field | Meaning |
|---|---|
| `result` | `ok`, `error` when a call failed, `panicked` when the test panicked, or `watchdog` |
| `frames` | Steps taken |
| `step_ms` | The steps' wall times in milliseconds: `mean`, `median`, `p95`, `p99`, and `max` |
| `failed_call` | The last call that failed, with its frame and error. A call fails when it returns an error, or with the error `panicked` when a panic ends it |
| `files` | Files the driver wrote, including `failure.png`: the frame as it stood when a call last returned an error, or when the driver dropped during a panic |

The rest of the report holds the run's detail:

| Field | Meaning |
|---|---|
| `probes` | Every change of a probe's value, with its frame |
| `calls` | Every driver call with the frame it started on. Its `resolved` field holds what the call's selectors resolved to: the entity found and, for pointer actions, the position. |
| `step_ms` | The wall time of every step in milliseconds, including the time to keep its frame while recording |
| `stalls` | Each step that took three frame times or longer, 50 ms at 60 frames a second, with its frame |

A panic inside a call, such as in a `step_until` condition, reaches the test unchanged.
The report fails that call with `panicked`. A test that catches the panic can make further
calls, and the report records them. Whether the game can step again is up to the game: a
game system that panicked may have left its world half changed.

## Command line

Agents act through one shell command at a time. The `birdwatch` command line drives a game
that serves itself under a driver, one command per call, with no test to compile.

### Serve a game

The game opts in with the `serve` feature and a few lines in its `main`. `serving()` holds
when `birdwatch start` started the process, so the game needs no flag of its own:

```rust
if bevy_birdwatch::serving() {
    bevy_birdwatch::serve(my_game::app(headless(DefaultPlugins.build(), default())));
}
```

Install the command line with `cargo install birdwatch`, at the release of the game's
bevy_birdwatch, since the two speak one protocol version. Then:

```text
birdwatch start -- cargo run -p my_game   # returns once the game serves
birdwatch start --window 640x360@2 -- cargo run -p my_game   # or in a window of its own
birdwatch probes                          # every probe's value
birdwatch wait screen=Menu                # steps until a probe reads a value
birdwatch wait drawn                      # steps until a frame drew with every pipeline
birdwatch step 30
birdwatch shot menu                       # prints the PNG's path, or fails on an undrawn frame
birdwatch stop                            # returns once the game wrote its report
```

`start --window WIDTHxHEIGHT` emulates a window of that size in logical pixels, and
`@SCALE` after it a screen with that scale factor, as `DriverBuilder::window` and
`DriverBuilder::scale_factor` do. `start` passes it to the game in `BIRDWATCH_WINDOW`,
which `serve` reads. Without it, the game's own window holds. `start` refuses a window past
16384 physical pixels on a side, and the game refuses one past its GPU's largest texture.

### Act on the game

`ui` prints the visible UI as a tree of test ids, names, and text, each with its centre
and size in pixels of a shot, the pixels `click X,Y` takes at any scale factor. An agent
reads the screen as text before it clicks:

```text
birdwatch ui                                 # id:play @ 640,335 220x56 / text:"PLAY" ...
birdwatch click text:PLAY                    # or id:play, name:Robin, 640,360
birdwatch click "text:OK in id:dialog"       # OK inside the dialog; nth:2 takes the third match
birdwatch click 'text:"Row in nth:2"'        # a value in double quotes is all text
birdwatch drag id:feather id:basket
birdwatch tap text:PLAY                      # a finger down and up, two frames
birdwatch swipe 100,100 400,100              # four moves, or --steps N
birdwatch scroll id:journal-list -120        # wheel down; positive turns it up, as in Bevy
birdwatch key D --frames 30                  # KeyCode names, or D, Space, Shift, Esc ...
birdwatch key W --down                       # held until `key W --up`
birdwatch mouse left --frames 2
birdwatch type "Robin"
birdwatch burst walk 10 6 --crop 640x360     # six shots ten frames apart, tiled
birdwatch record clip                        # ... steps ... then `birdwatch record stop`
birdwatch frame-time 0.001                   # each later step advances 1 ms of game time
birdwatch frame-time                         # 1/60 s again
```

`frame-time` slows the game's clock to look at a quick animation step by step, without
changing the game. Steps stay steps: `step 30` still takes 30 frames, which cover 30 ms
at 0.001, and `wait --max 600` gives up after 600 frames, so a slowed game needs more
steps to get anywhere. A recording running keeps its frame rate and plays the slowed
steps in slow motion.

### Crop, compare, and measure shots

`shot` and `burst` fail with code 2 on a frame that drew without some render pipeline,
and print why, a shader's compile error included. `--undrawn` takes the shot anyway and
prints the same as a warning, which `--json` puts in the response's `warnings`.

`shot` and `burst` also take `--crop` and `--scale`. `--crop X,Y,WIDTHxHEIGHT` keeps a region,
in the pixels `click X,Y` takes, and `--crop WIDTHxHEIGHT` keeps the centre. `--scale N`
then makes each pixel an N by N block. `diff A B` compares two shots in the session
folder, named as `shot` names them. It needs no running game:

```text
birdwatch shot door --crop 310,495,100x170 --scale 3    # 300x510, each pixel a 3x3 block
birdwatch burst open 5 6 --crop 310,495,100x170 --scale 3
birdwatch diff before after                  # 2048 pixels differ in 624,344,72x32
                                             # file .../diff-before-after.png
birdwatch diff before after --tolerance 2    # channels 2 apart still match
birdwatch diff before after --out walked     # marks into walked.png
```

`pixel SHOT X,Y` prints one pixel's RGBA values, and `measure SHOT` prints each channel's
mean, spread, lowest and highest value, of the whole shot or of a region given with
`--crop`. Like `diff`, both read shots in the session folder and need no running game:

```text
birdwatch pixel door 330,520                 # 330,520 = 51 178 191 255 (#33b2bfff)
birdwatch measure door --crop 310,495,100x170
                                             # 17000 pixels in 310,495,100x170
                                             # mean   51.0 178.0 191.0 255.0
                                             # spread 0.0 0.0 0.0 0.0 ...
```

`diff` prints `no pixels differ` and exits 0 when the shots match. When some pixels
differ, it prints their count and the box around them, as `X,Y,WIDTHxHEIGHT` that
`--crop` takes. It writes the second shot dimmed to grey with those pixels in magenta, as
`diff-A-B.png` unless `--out` names another file, and exits 2, so a script can check that
nothing changed. Under `--json` it prints `{"count": 0}`, or the count, the box as
`[x, y, width, height]`, and the marked image in `files`. Shots of two sizes, and a shot
that cannot be read, fail with exit code 2.

### Run a script

A script holds these commands in a file, one per line as typed after `birdwatch`. Lines
split into words as a POSIX shell splits them: a `#` that starts a word starts a comment,
and quotes and backslashes keep spaces and `#` in a word. With a game command after `--`, `run` starts the game, runs the
script, and stops the game. It stops the game after a failure too, and reports the line
that failed:

```text
# menu.bw
wait screen=Menu
wait text:PLAY                               # the button a frame or more after the screen
click text:PLAY
shot round
```

```text
birdwatch run menu.bw -- cargo run -p my_game
birdwatch run menu.bw --window 640x360@2 -- cargo run -p my_game
```

### Sessions and exit codes

The game advances only while a command steps it. Its session folder holds its log, shots,
and report. `stop` waits until the game has written its report. The game writes any
recording still running before it answers, and that part has no limit. `--timeout`
bounds the wait after the answer, 600 seconds unless given. `stop` fails with code 2
when the game is still finishing then, and leaves it to finish, and when the game ended
without writing its report. A `start` that fails ends the game and every process it started.
On Windows, a launcher that exited before its game served, such as a script that starts
the game and returns, can leave the game running. The folder is `target/birdwatch/sessions/default` under the working directory
unless `--session` names another session or `--sessions` another folder for them. Each
command prints a few lines, and its errors to stderr. With `--json`, every line it prints
is a JSON object on stdout: the game's answer, what `start` started, what `diff` found,
or `{"error": ...}` for an error the command line found itself.

| Exit code | Meaning |
|---|---|
| 0 | The command did what it asked. |
| 2 | The command failed, or `diff` found pixels that differ. |
| 3 | No game serves the session, or the game went away, as when its watchdog ended a hung step. |

The command line and the game exchange JSON lines over loopback TCP. The JSON Schemas of
requests, responses, and the session file are in
[`crates/protocol/schema/`](https://github.com/bitswizzle/bevy_birdwatch/tree/main/crates/protocol/schema). The game names its protocol version
in the session file, and a command line of another version refuses it with code 2, except
for `stop`.

## Reference

### Cargo features

| Feature | Default | Effect |
|---|---|---|
| `winit` | yes | `headless` removes the OS window. winit needs a platform backend, such as Bevy's `x11` or `wayland` feature, which a windowed game already enables. |
| `ui` | yes | Bevy's UI keeps drawing through the camera it would have used, and selectors find UI text and point at UI nodes. |
| `picking` | yes | Clicks, drags, and scrolls, and touches as picking's touch pointers. |
| `gamepad` | yes | Virtual gamepads. |
| `gilrs` | yes | Gamepads plugged into the machine do not reach driven runs. Enables `gamepad`. |
| `audio` | yes | Driven runs open no audio device. Their sound plays through birdwatch's mixer, and recordings keep it as a WAV. See [Sound](#sound). |
| `serve` | no | `serve`, which lets the `birdwatch` command line drive a running game. |
| `av1` | no | Recordings also as AV1 video in an MP4. |
| `opus` | no | The MP4 also carries the run's sound as an Opus track. Enables `av1` and `audio`. |

### Run without a display

Driven runs need a GPU adapter but no display. On a machine without a GPU, Mesa's lavapipe
software Vulkan driver works:

```sh
sudo apt-get install mesa-vulkan-drivers
VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json) cargo test
```

Debian-based distributions name the driver file after the architecture, such as
`lvp_icd.x86_64.json`. This repository's CI runs the example game's tests this way.

### The watchdog

A step that never finishes cannot be recovered inside the process. After 60 s without a
finished step, the watchdog writes the report, naming the hung call, and aborts the
process. The abort also ends the other tests in the same binary. `DriverBuilder::watchdog`
sets another limit.

### Logging

Bevy can set the global logger only once per process. The first driven app keeps its
`LogPlugin`, and later apps log through that logger.

## Contributing

Issues are welcome, and [CONTRIBUTING.md](https://github.com/bitswizzle/bevy_birdwatch/blob/main/CONTRIBUTING.md)
says how to file them. Pull requests come only from the maintainer for now.

Every crate lives in `crates/`:

| Folder | Crate | What it is |
|---|---|---|
| `crates/birdwatch` | `bevy_birdwatch` | The library |
| `crates/protocol` | `birdwatch-protocol` | The command line's JSON-lines protocol and its schemas |
| `crates/diff` | `birdwatch-diff` | Which pixels differ between two shots, for the library and the command line |
| `crates/cli` | `birdwatch` | The `birdwatch` command line |
| `crates/meadow` | `meadow` | The example game, whose tests exercise the library |
| `crates/sunlit` | `sunlit` | A 3D scene whose sun casts shadows, whose tests exercise shots of 3D games |

The tests run each driven app on the GPU. They also start child processes of the test
binary to check the logger, a clean exit, and the watchdog.

## License

Licensed under either the [MIT license](https://github.com/bitswizzle/bevy_birdwatch/blob/main/LICENSE-MIT) or the
[Apache License 2.0](https://github.com/bitswizzle/bevy_birdwatch/blob/main/LICENSE-APACHE), at your option.
