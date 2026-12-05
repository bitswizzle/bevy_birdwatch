# Changelog

Every release of `bevy_birdwatch`, `birdwatch-cli`, `birdwatch-diff`, and
`birdwatch-protocol`. The four crates release together under one version. Until 1.0, a
release that breaks a public item, the script format, the report's fields, the protocol,
or an exit code raises the minor version.

## 0.1.0 - unreleased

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
