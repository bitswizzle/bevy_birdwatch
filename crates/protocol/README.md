# birdwatch-protocol

The JSON-lines protocol between the `birdwatch` command line,
[birdwatch-cli](https://crates.io/crates/birdwatch-cli), and a Bevy game served with
[bevy_birdwatch](https://crates.io/crates/bevy_birdwatch). A client connects over
loopback TCP, writes one request as a line, and reads one response as a line.

Most users need neither this crate nor the protocol. They use the command line. A
client in another language can check its messages against the JSON Schemas in
[`schema/`](https://github.com/bitswizzle/bevy_birdwatch/tree/main/crates/protocol/schema).

The game names its protocol version in its session file, and a client refuses a game of
another version.

Licensed under either the MIT license or the Apache License 2.0, at your option.
