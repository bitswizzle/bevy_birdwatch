//! The protocol between the `birdwatch` command line and a game served with
//! `bevy_birdwatch::serve`: JSON lines over loopback TCP. The client connects, writes one
//! [`Request`] as a line, reads one [`Response`] as a line, and closes the connection.
//!
//! Both directions have JSON Schemas, generated from these types and committed under
//! `schema/`, so clients in other languages can check their messages. The `schema`
//! feature derives `schemars::JsonSchema` for the types, which only regenerating the
//! committed schemas needs.
//!
//! The enums are `#[non_exhaustive]`, so a release can add a request without breaking
//! code that matches on them. A change a released client or game could not read changes
//! [`PROTOCOL`] instead.

use std::{collections::BTreeMap, num::NonZeroU32};

use serde::{Deserialize, Serialize};

/// What a client asks a served game to do. Every request runs to its end before the
/// game answers, and the game advances only while a request steps it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Request {
    /// Advance the game `frames` frames.
    Step {
        /// How many frames to step.
        frames: u32,
    },
    /// Step until the probe `probe` reads `value`, at most `max_frames` frames. The
    /// response's `steps` says how many it took, 0 when it already read so.
    Wait {
        /// The probe to read.
        probe: String,
        /// The value to wait for, as the probe reads it.
        value: String,
        /// How many frames to step before failing.
        max_frames: u32,
    },
    /// Step until the selector matches an entity, at most `max_frames` frames, such as
    /// until a button a click needs has been built. The response's `steps` says how many
    /// it took.
    WaitFor {
        /// What to wait for.
        target: Selector,
        /// How many frames to step before failing.
        max_frames: u32,
    },
    /// Step until the last frame drew with every render pipeline it needed, at most
    /// `max_frames` frames, as `Driver::step_until_drawn` does. A frame lacks one while a
    /// shader file it needs has not loaded yet, and after a shader the game queued a
    /// pipeline for failed to compile. A failed shader fails the request at once with the
    /// compiler's error, since no later frame can draw it. The response's `steps` says
    /// how many it took, 0 when the last frame already had them.
    WaitDrawn {
        /// How many frames to step before failing.
        max_frames: u32,
    },
    /// Read every probe now, into the response's `probes`.
    Probes,
    /// Save a shot of the current frame as `<name>.png` in the session's folder, or at
    /// `name` when it has an extension, cropped first and then enlarged. Fails when the
    /// frame drew without some render pipeline the game queued, unless `undrawn`.
    Shot {
        /// The file name.
        name: String,
        /// The part of the shot to keep, or all of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Crop>,
        /// How many times to enlarge what is kept, each pixel becoming a block that many
        /// pixels wide and tall, or 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<NonZeroU32>,
        /// Take the shot of a frame that drew without some render pipeline, rather than
        /// fail. The response's `warnings` then says what the frame lacked.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        undrawn: bool,
    },
    /// Click the target: move the pointer there, press, and release the left button,
    /// three frames in all.
    Click {
        /// What to click.
        target: Target,
    },
    /// Press the left button at `from`, move to `to`, and release there, seven frames in
    /// all.
    Drag {
        /// Where the drag starts.
        from: Target,
        /// Where it ends.
        to: Target,
    },
    /// Move the pointer over the target and turn the mouse wheel, two frames in all.
    Scroll {
        /// Where to scroll.
        target: Target,
        /// Logical pixels the wheel turns sideways, positive to the right, as Bevy's
        /// `MouseWheel` counts them.
        #[serde(default)]
        dx: f32,
        /// Logical pixels the wheel turns, positive up and negative down, as Bevy's
        /// `MouseWheel` counts them.
        dy: f32,
    },
    /// Move the pointer to the target without pressing, one frame.
    Point {
        /// Where to point.
        target: Target,
    },
    /// Tap the target with a finger on the touch screen: put it down and lift it, two
    /// frames in all.
    Tap {
        /// What to tap.
        target: Target,
    },
    /// Put a finger down at `from`, move it to `to` in `steps` moves of a frame each, at
    /// least one, and lift it there, `steps` frames and two more in all.
    Swipe {
        /// Where the swipe starts.
        from: Target,
        /// Where it ends.
        to: Target,
        /// How many moves it takes from `from` to `to`.
        steps: u32,
    },
    /// Press a key and keep it down, without stepping.
    KeyPress {
        /// The key, as Bevy's `KeyCode` names it, such as `KeyW` or `Space`.
        key: String,
    },
    /// Release a key, without stepping.
    KeyRelease {
        /// The key.
        key: String,
    },
    /// Hold a key down for `frames` frames and release it.
    KeyHold {
        /// The key.
        key: String,
        /// How many frames to hold it.
        frames: u32,
    },
    /// Type text, one frame per character.
    TypeText {
        /// The text.
        text: String,
    },
    /// Press a mouse button and keep it down, without stepping.
    MousePress {
        /// The button.
        button: MouseButton,
    },
    /// Release a mouse button, without stepping.
    MouseRelease {
        /// The button.
        button: MouseButton,
    },
    /// Hold a mouse button down for `frames` frames and release it.
    MouseHold {
        /// The button.
        button: MouseButton,
        /// How many frames to hold it.
        frames: u32,
    },
    /// Read the visible UI, into the response's `ui`.
    Ui,
    /// Take `count` shots `every` frames apart and tile them into one sheet, as
    /// `<name>.png` in the session folder, each cropped and enlarged as [`Request::Shot`]
    /// does.
    Burst {
        /// The file name.
        name: String,
        /// Frames between shots.
        every: u32,
        /// How many shots, at least one.
        count: NonZeroU32,
        /// The part of each shot to keep, or all of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Crop>,
        /// How many times to enlarge what is kept of each shot, or 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<NonZeroU32>,
        /// Take shots of frames that drew without some render pipeline, as
        /// [`Request::Shot`]'s `undrawn` does.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        undrawn: bool,
    },
    /// Start recording every frame stepped from now on as `name`.
    Record {
        /// The recording's name.
        name: String,
    },
    /// Stop recording and write the recording's files.
    RecordStop,
    /// Set the game time each step advances from the next step on, as
    /// `Driver::set_frame_time` does. Steps still count frames, so `frames` and
    /// `max_frames` cover less game time once the frame time is smaller. A recording
    /// running keeps its frame rate, so the steps after a change play in slow or fast
    /// motion, their sound stretched to match. Fails for a negative number of seconds.
    FrameTime {
        /// The game time each step advances, in seconds, such as `0.001`. Birdwatch steps
        /// `1/60` unless told otherwise.
        seconds: f64,
    },
    /// End the game. It writes its report and exits after answering.
    Stop,
}

/// Which part of a shot to keep, in pixels of a shot from its top left, the pixels a
/// [`Target::Position`] names. A crop with no pixel, or a region that reaches past the
/// shot, fails the request.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
// Untagged, so the `[width, height]` that bursts took before regions keeps its meaning.
#[serde(untagged)]
#[non_exhaustive]
pub enum Crop {
    /// The centre, `[width, height]` pixels, or the whole shot along a side where it is
    /// smaller.
    Centre([u32; 2]),
    /// The region `[x, y, width, height]`, which must lie inside the shot.
    Region([u32; 4]),
}

/// Which entity an action targets, as birdwatch's `Select` does: one of a test id, a Bevy
/// `Name`, or a visible UI text, optionally only inside the entity another selector
/// matches, and optionally the `nth` of several matches, counting from 0.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Selector {
    /// What the entity is matched by.
    #[serde(flatten)]
    pub by: By,
    /// Only entities inside the one this selector matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Box<Selector>>,
    /// The match at this index, in entity order, when several match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nth: Option<usize>,
}

/// What a [`Selector`] matches an entity by.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum By {
    /// The entity's test id.
    Id(String),
    /// The entity's Bevy `Name`.
    Name(String),
    /// The text a visible UI text node reads.
    Text(String),
}

/// Where a pointer action goes: a position, or where the entity a selector matches shows.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[non_exhaustive]
pub enum Target {
    /// A position in pixels of a shot, from its top left.
    Position {
        /// Pixels from the left.
        x: f32,
        /// Pixels from the top.
        y: f32,
    },
    /// The entity this selector matches.
    Selector(Selector),
}

/// A mouse button.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MouseButton {
    /// The left, primary button.
    Left,
    /// The right, secondary button.
    Right,
    /// The middle button.
    Middle,
}

/// A visible UI node with a test id, a name, or text, as [`Request::Ui`] lists it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UiNode {
    /// How many listed nodes it sits inside.
    pub depth: usize,
    /// Its test id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Its Bevy `Name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The text it reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Its centre and size, `[x, y, width, height]` in pixels of a shot.
    pub rect: [f32; 4],
}

/// A served game's answer to one [`Request`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Response {
    /// The frame the game is on after the request.
    pub frame: u64,
    /// Why the request failed, when it did. A failed request may still have stepped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Each change of a probe's value while the request ran, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<ProbeChange>,
    /// Files the request wrote, as absolute paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// What the request did that the client should know of though it succeeded, such as
    /// a shot it was asked to take of a frame that lacked a render pipeline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// For [`Request::Probes`]: every probe's value, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probes: Option<BTreeMap<String, String>>,
    /// For [`Request::Wait`] and [`Request::WaitFor`]: how many frames the wait stepped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// For [`Request::Ui`]: the visible UI, depth first, each node after the one it sits
    /// in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<Vec<UiNode>>,
}

/// A probe's new value and the frame it was read on.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ProbeChange {
    /// The frame the value was read on.
    pub frame: u64,
    /// The probe's name.
    pub probe: String,
    /// Its new value.
    pub value: String,
}

/// The file a served game writes as `session.json` in its session folder once it accepts
/// requests, so a client finds it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Session {
    /// The loopback address the game accepts requests on, such as `127.0.0.1:40123`.
    pub address: String,
    /// The game's process id.
    pub pid: u32,
    /// The [`PROTOCOL`] version the game speaks. A game from before versioning lacks it,
    /// which reads as 0.
    #[serde(default)]
    pub protocol: u32,
}

/// The version of this protocol. A client checks a game's [`Session::protocol`] against
/// its own before it sends anything but [`Request::Stop`], so a command line and a game
/// built against different releases fail with a clear error rather than a parse error.
/// It changes with every change to the messages a released client or game could not read.
pub const PROTOCOL: u32 = 4;

/// The environment variable through which a client tells the game it starts which folder
/// is its session's. Without it, a game serves the `default` session.
pub const SESSION_DIR_VAR: &str = "BIRDWATCH_SESSION_DIR";

/// The environment variable through which a client tells the game it starts which window
/// to emulate, as a [`WindowSize`] in its text form, such as `1920x1080@2`. Without it,
/// the game's own window holds.
pub const WINDOW_VAR: &str = "BIRDWATCH_WINDOW";

/// The window a driven run emulates: its size in logical pixels, and the scale factor of
/// the screen it shows on, if one is given. Its text form is `WIDTHxHEIGHT` or
/// `WIDTHxHEIGHT@SCALE`, such as `800x600` or `640x360@2`, which parsing and display
/// both keep to. Shots are the size times the scale factor in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSize {
    /// The width in logical pixels, at least 1.
    pub width: u32,
    /// The height in logical pixels, at least 1.
    pub height: u32,
    /// The screen's scale factor, finite and above 0, or `None` for the screen the game
    /// would get without the option.
    pub scale_factor: Option<f32>,
}

impl std::str::FromStr for WindowSize {
    type Err = String;

    /// Reads `WIDTHxHEIGHT` or `WIDTHxHEIGHT@SCALE`. Fails, naming the text and the form
    /// it should have, on anything else, on a zero width or height, and on a scale factor
    /// that is not a finite number above 0.
    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = |why: &str| format!("the window {text:?} {why}; give it as WIDTHxHEIGHT or WIDTHxHEIGHT@SCALE, such as 1920x1080@2");
        let (size, scale) = match text.split_once('@') {
            Some((size, scale)) => (size, Some(scale)),
            None => (text, None),
        };
        let (width, height) = size.split_once('x').ok_or_else(|| wrong("has no WIDTHxHEIGHT"))?;
        let side = |side: &str| side.parse::<u32>().ok().filter(|&pixels| pixels > 0);
        let (Some(width), Some(height)) = (side(width), side(height)) else { return Err(wrong("needs a width and a height of at least 1 pixel")) };
        let scale_factor = match scale {
            Some(scale) => Some(scale.parse::<f32>().ok().filter(|factor| factor.is_finite() && *factor > 0.0).ok_or_else(|| wrong("needs a scale factor above 0"))?),
            None => None,
        };
        Ok(Self { width, height, scale_factor })
    }
}

impl std::fmt::Display for WindowSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)?;
        if let Some(scale) = self.scale_factor { write!(f, "@{scale}")?; }
        Ok(())
    }
}

/// The name of the file a served game announces itself in, inside its session folder.
pub const SESSION_FILE: &str = "session.json";

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the crop's wire forms from #74: two numbers are a centre, as bursts took them
    /// under protocol 1, and four are a region. Options left at their defaults stay out of
    /// the request.
    #[test]
    fn crops_read_as_centres_or_regions() {
        let burst: Request = serde_json::from_str(r#"{"command":"burst","name":"walk","every":10,"count":6,"crop":[640,360]}"#).unwrap();
        assert!(matches!(burst, Request::Burst { crop: Some(Crop::Centre([640, 360])), scale: None, .. }), "{burst:?}");
        let shot: Request = serde_json::from_str(r#"{"command":"shot","name":"door","crop":[310,495,100,170],"scale":3}"#).unwrap();
        assert_eq!(shot, Request::Shot { name: "door".into(), crop: Some(Crop::Region([310, 495, 100, 170])), scale: NonZeroU32::new(3), undrawn: false });
        assert!(serde_json::from_str::<Request>(r#"{"command":"shot","name":"door","crop":[1,2,3]}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"command":"shot","name":"door","scale":0}"#).is_err());
        let plain = Request::Shot { name: "menu".into(), crop: None, scale: None, undrawn: false };
        assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"command":"shot","name":"menu"}"#);
    }

    /// Pins the window's text form from #97 and #98, `WIDTHxHEIGHT` with an optional
    /// `@SCALE`, which `birdwatch start --window` takes and the game reads back from
    /// [`WINDOW_VAR`].
    #[test]
    fn windows_read_as_a_size_and_a_scale_factor() {
        assert_eq!("800x600".parse(), Ok(WindowSize { width: 800, height: 600, scale_factor: None }));
        assert_eq!("640x360@2".parse(), Ok(WindowSize { width: 640, height: 360, scale_factor: Some(2.0) }));
        assert_eq!("1920x1080@1.5".parse::<WindowSize>().unwrap().to_string(), "1920x1080@1.5");
        assert_eq!("800x600".parse::<WindowSize>().unwrap().to_string(), "800x600");
        for wrong in ["800", "0x600", "800x0", "-1x600", "800x600@0", "800x600@-2", "800x600@inf", "800x600@", "800 x 600"] {
            let error = wrong.parse::<WindowSize>().unwrap_err();
            assert!(error.contains(&format!("{wrong:?}")) && error.contains("WIDTHxHEIGHT@SCALE"), "{wrong}: {error}");
        }
    }
}
