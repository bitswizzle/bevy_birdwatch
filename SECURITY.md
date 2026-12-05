# Security

## Supported versions

Only the latest release of `bevy_birdwatch`, `birdwatch`, `birdwatch-diff`, and
`birdwatch-protocol` gets fixes. Until 1.0, a fix lands in a new release rather than a
patch to an older minor version.

## Report a vulnerability

Report it privately through
[Report a vulnerability](https://github.com/bitswizzle/bevy_birdwatch/security/advisories/new),
not in a public issue. Include the affected version, what an attacker can do, and how to
reproduce it.

A served game listens on a loopback TCP port for the `birdwatch` command line, without
authentication. Any process on the same machine can drive it. That is by design for a
development tool, so a report about it needs a way to reach the port from another machine.
