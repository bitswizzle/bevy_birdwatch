# The driver runs in the test process

Tests drive a game through a driver that owns its app in the same process, so they read and change the world with the game's own types. We rejected an out-of-process runner that tests would control over a socket, even though test edits would then never rebuild the game. Tests would lose type safety and world access, and in the game this crate came from a test change rebuilds in 0.5 to 1.5 s anyway. A socket front-end for agents builds on the driver instead of replacing it.
