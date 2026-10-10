//! The protocol between the `birdwatch` command line and a game served with
//! `bevy_birdwatch::serve`: JSON lines over loopback TCP. The client connects, writes one
//! [`Request`] as a line, reads one [`Response`] as a line, and closes the connection.
//!
//! Both directions have JSON Schemas, generated from these types and committed under
//! `schema/`, so clients in other languages can check their messages.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a client asks a served game to do. Every request runs to its end before the
/// game answers, and the game advances only while a request steps it.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "command", rename_all = "snake_case")]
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
    /// Read every probe now, into the response's `probes`.
    Probes,
    /// Save a shot of the current frame as `<name>.png` in the session's folder, or at
    /// `name` when it has an extension.
    Shot {
        /// The file name.
        name: String,
    },
    /// End the game. It writes its report and exits after answering.
    Stop,
}

/// A served game's answer to one [`Request`].
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq, Default)]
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
    /// For [`Request::Probes`]: every probe's value, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probes: Option<BTreeMap<String, String>>,
    /// For [`Request::Wait`]: how many frames the wait stepped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
}

/// A probe's new value and the frame it was read on.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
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
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The loopback address the game accepts requests on, such as `127.0.0.1:40123`.
    pub address: String,
    /// The game's process id.
    pub pid: u32,
}

/// The environment variable through which a client tells the game it starts which folder
/// is its session's. Without it, a game serves the `default` session.
pub const SESSION_DIR_VAR: &str = "BIRDWATCH_SESSION_DIR";

/// The name of the file a served game announces itself in, inside its session folder.
pub const SESSION_FILE: &str = "session.json";
