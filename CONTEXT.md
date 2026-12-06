# Birdwatch

Birdwatch lets tests and agents drive a Bevy game one frame at a time without an OS window, read its world, and keep images of what it shows.

## Language

**Driver**:
The owner of a game's app during a driven run. Nothing in the game advances unless the driver steps it.
_Avoid_: runner, harness, controller

**Driven run**:
A game running under a driver, without a window, rendered offscreen if it renders at all.
_Avoid_: capture, headless run, scripted run

**Step**:
One advance of the game by exactly one frame, with game time moving by the frame time.
_Avoid_: tick, update

**Frame time**:
The game time one step advances, 1/60 s unless the driver is built with or later set to another.
_Avoid_: delta, timestep

**Shot**:
An image of the frame the last step rendered, read back without rendering again or advancing the game.
_Avoid_: capture, screenshot, snapshot

**Drawn**:
Said of a frame when every render pipeline the game queued had compiled: none waited for a shader file still loading, and none had a shader that failed to compile. Bevy does not say which pipelines a frame used, so a failed one counts against every frame.
_Avoid_: complete, settled, ready

**Diff**:
The pixels that differ between two shots of one size: how many, the box around them, and an image with them marked.
_Avoid_: comparison, delta, change

**Recording**:
The shots of every step between a start and a stop, kept as one animation.
_Avoid_: video, clip, burst

**Test id**:
A label a game puts on an entity so drivers can find it, without the label having to be visible or unique.
_Avoid_: tag, ring, marker

**Device handle**:
A driver's keyboard, mouse, gamepad, or finger on the touch screen, borrowed for a call, through which raw input reaches the game.
_Avoid_: device, input proxy

**Selector**:
A description of which entities an action targets, by test id, name, visible text, component, or position in a subtree.
_Avoid_: query, target, locator

**Lockstep**:
Several drivers stepped together in a fixed order, such as a server and its clients.
_Avoid_: flock, group, cluster

**Probe**:
A named reading of game state as text, registered by the game, that the report follows over a driven run.
_Avoid_: watch, metric, observer

**Report**:
The record of a driven run: every driver call with its frame, every probe change, step timings, and the files written.
_Avoid_: log, summary, trace

**Session**:
A driven run served to the command line under a name, with a folder that holds its address, log, shots, and report.
_Avoid_: connection, instance, server
