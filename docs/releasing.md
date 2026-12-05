# Releasing

The four published crates share one version and release together. `meadow` and `sunlit`
are examples and are never published.

## Before a release

1. Land every pull request for the release on `main`, and wait for CI on `main`.
2. Set the version in each published crate's `Cargo.toml` and in the root manifest's
   `[workspace.dependencies]`, and move the changelog's `unreleased` entry under the
   version and date.
3. Change `birdwatch_protocol::PROTOCOL` if a released command line or game could not
   read the new messages.

## Publish

Publish in dependency order, from a clean checkout of the release commit on `main`. Each
crate must be on crates.io before the next one resolves it.

```sh
cargo publish -p birdwatch-protocol
cargo publish -p birdwatch-diff
cargo publish -p bevy_birdwatch --features bevy/x11
cargo publish -p birdwatch-cli
```

`bevy_birdwatch` publishes with `--features bevy/x11` because cargo verifies a package by
building it alone, and its default `winit` feature needs a platform backend, which a game
always brings. The flag affects only that build, not the published manifest.

To check a release without publishing, package every crate. Cargo resolves the crates'
dependencies on each other from the local packages:

```sh
cargo package --workspace --exclude meadow --exclude sunlit --no-verify
```

Then tag the release commit, signed, and push the tag:

```sh
git tag -s v0.1.0 -m "v0.1.0"
git push origin v0.1.0
```
