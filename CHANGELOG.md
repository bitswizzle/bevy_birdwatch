# Changelog

Every release of `bevy_birdwatch`, `birdwatch`, `birdwatch-diff`, and
`birdwatch-protocol`. The four crates release together under one version. Until 1.0, a
release that breaks a public item, the script format, the report's fields, the protocol,
or an exit code raises the minor version.

## 0.1.x - unreleased

### Added

- Touch input: `Driver::touch` for several fingers at once, `Driver::tap` and
  `Driver::swipe`, and `birdwatch tap` and `birdwatch swipe` with their protocol requests.
  Fingers reach Bevy's `Touches` and, with the `picking` feature, picking's touch pointers
  (#99).
- `birdwatch --version`, which prints the command line's release, so a game's docs can
  check it matches the game's bevy_birdwatch.
- `DriverBuilder::window` and `birdwatch start --window WIDTHxHEIGHT`, which set the size
  a driven run renders at without a setting of the game's (#97).
- `DriverBuilder::scale_factor` and `--window WIDTHxHEIGHT@SCALE`, which emulate a screen
  with another scale factor. Pointer positions and `birdwatch ui` rects stay in pixels of
  a shot (#98).
- A recording that writes only the WAV keeps no frames and needs no renderer, so a
  dedicated server on `MinimalPlugins` can record its sound. Such a recording fails to
  start with `DriveError::NoSound` on an app that plays no sound through birdwatch (#62).
- `Driver::set_frame_time`, the protocol's `frame_time` request, and `birdwatch
  frame-time [SECONDS]` change the game time each later step advances, to look at a quick
  animation step by step. A recording running keeps its frame rate and plays the changed
  steps in slow or fast motion, with their sound stretched to match (#73).

### Changed

- The offscreen image takes the window's scale factor instead of 1, so a game that sets
  `scale_factor_override` now draws its UI and text at that factor, as in its window (#98).

### Fixed

- Point and spot light shadows in driven runs take their level-of-detail origin from the
  camera the window would have used, and Bevy no longer warns that no entity has
  `ShadowLodOrigin`. A `ShadowLodOrigin` the game places wins (#77).
- A finger lifted and put down again under the same id before a step no longer loses its
  picking pointer: with the `picking` feature, the id stays taken until the next step, and
  `down` on it fails with the new `DriveError::FingerLifting`. `tap` and `swipe` skip such
  an id. A finger lifted after the game turned touch off in picking's settings no longer
  leaves its pointer behind (#99).
- A finger lifted after the game turned touch off in picking's settings cancels its
  pointer's press, so a later finger on the same id no longer drags what it pressed. The
  driver, not picking, retires touch pointers, each by its own entity: picking took the
  pointer of a finger put down on the id after touch was turned on again (#99).
- A UI node's selector position and its `birdwatch ui` rect include the UI camera's
  viewport origin, so a click or tap on a selector lands on its node under a camera
  viewport that does not start at the image's top left (#98).
- `CursorMoved`, the window's cursor, and `TouchInput` convert shot pixels at the
  offscreen image's scale factor, as cameras and picking do, so a game that sets
  `scale_factor_override` after the build no longer sees its cursor and fingers off what
  it draws. The README and docs state that the window's size and scale factor are fixed
  when the driver is built (#98).
- The window's cursor holds a pointer's position in physical pixels, so it stays inside
  the window after the game changes its scale factor override. At an override raised from
  2 to 3, a point near the far corner of the shot left both of the window's cursor
  accessors at `None` (#98).
- A window whose physical size is past the GPU's largest texture side fails the build
  with `DriveError::BadWindow`, and a served game exits with code 2, where making the
  offscreen image panicked for a window such as 65536x65536. `--window` refuses a side past
  16384 physical pixels before starting the game (#97).
- A `ShadowLodOrigin` a game's observer inserts on another entity in answer to
  birdwatch's own marker wins, as any marker the game places does. Birdwatch's marker
  stayed beside it and, on a lower entity, took the origin (#77).
- A target such as `NaN,100` or `inf,1` on the command line is refused, naming it, where it
  was sent as a position whose JSON held `null` (#99).
- A recording streams its sound to a scratch file, as it does its frames, so a long
  recording no longer holds about 23 MB of sound per minute in memory. It collects sound
  only when one of its formats writes sound (#61).
- A recording no longer rounds a frame time that is not one over a whole number of
  seconds, such as 1/7.5 s, to the millisecond, which let a long MP4's picture drift
  from its sound. The MP4 keeps the frame time exactly. The animated PNG takes the
  closest fraction its 16-bit delay holds, 2/15 s for 1/7.5 s, and holds a frame up to
  65,535 s rather than 65.535 s (#63).
- Two drivers that record under one name into one folder keep their frames and sound in
  scratch files of their own. They shared one, so the second start emptied the first's
  sound, and the second stop wrote a WAV of no samples.
- `Lockstep::start_recording` fails with the new `DriveError::ViewKeepsNoFrames` when the
  first view's formats write a picture and another view's write none. The stop used to
  fail after the run, since that view kept no frames to stitch.
- Recorded sound holds exactly 48 stereo frames per millisecond. A 9 ms recording held 431
  instead of 432, since the mixer counted time in floating-point seconds.
- A recording started at a frame time of zero keeps 1 ms of sound per step, as its frames
  play. Its WAV and Opus track held no sound.
- A stitched lockstep recording's sound ends with its frames. When the first view kept a
  step more than another, the sound held that step too.
- The report's `stalls` measure each step against three of the frame time that step
  advanced. After `set_frame_time`, the threshold still came from the frame time at
  build, so a game slowed from 1 s to 1 ms a frame reported no stall under 3 s.
- A recording format that cannot be written no longer stops the others. `stop_recording`
  writes every format it can, lists them in the report, and returns the first failure.
  A folder in the MP4's place lost the WAV after it, and its sound with it.
- An MP4 records at any frame time. rav1e refuses a time base with a term past 32 bits,
  so at 5.000000001 s a recording that wrote before #63 failed. rav1e now takes the
  closest fraction it holds, and the MP4's timestamps stay exact.
- An MP4 of one step plays its frame for the frame time. muxide gave a lone frame one
  tick of its 90 kHz clock, so a step of 1 s made a video of 11 µs beside 1 s of sound.

## 0.1.0 - 2026-12-05

The first release on crates.io. Before it, games depended on the repository through Git,
and its history holds breaking changes without releases. This entry describes the crates
as they ship.

### Added

- `Driver`, which steps a Bevy game one frame at a time without a window, and `headless`,
  which prepares a game's default plugins for it.
- Shots of the stepped frame, crops and enlargements, bursts, and `diff::compare` for the
  pixels two shots differ in.
- Selectors by test id, name, and UI text, pointer actions through Bevy picking, and
  keyboard, mouse, and virtual gamepad input.
- Recordings as animated PNG, with the `av1` feature as AV1 in MP4, and with the `audio`
  feature the run's sound as WAV, or with `opus` as an Opus track in the MP4.
- `Lockstep` for servers and clients stepped together, `Link` for a simulated poor
  network, and paced drivers.
- Probes and `report.json`.
- `serve` and the `birdwatch` command line, with scripts, sessions, and JSON output.
- `Driver::pixel`, `Driver::measure`, `diff::measure`, and `birdwatch pixel` and
  `birdwatch measure`, which read a pixel's colour and a region's mean, spread, and range.

### Changed, for games that used the Git version

- A shot of a frame that drew without some render pipeline fails with
  `DriveError::Undrawn`, which carries each failed shader's compile error.
  `step_until_drawn` and `wait drawn` fail with it too, after one step, when a shader
  failed. `ShotOptions::undrawn()` and `--undrawn` take the shot anyway. The protocol is
  version 4.
- `DriveError::NeverHeld` names the line of the call that gave up, in a new `caller`
  field.
- Scripts split lines as a POSIX shell does: a `#` that starts a word starts a comment,
  and a backslash escapes the next character.

### Fixed

- The report records the call that panicked, and every call after a caught panic.
- Frame times over 250 ms advance game time by the whole frame.
- Every key has its logical key, so `ButtonInput<Key>` tells F1 from F2.
- Recorded sound keeps its last frame, its start position and duration, and its loop,
  and an empty or stopped sound is despawned or removed as in Bevy.
- Bevy's UI follows a higher-order camera, and clicks skip inactive cameras.
- A seeded link gives several clients the same losses and delays on every run.
- A failed `birdwatch start` ends every process it started, on Unix.
- `stop` waits for the report, and says when the game did not finish.
- Every served request lists the files it wrote.
- A client that sends or reads slowly no longer holds a served game.
