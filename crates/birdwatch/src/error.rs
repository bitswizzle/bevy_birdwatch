use std::time::Duration;

use bevy::math::{URect, UVec2};

use crate::Candidate;

/// Why a driver call could not do what it was asked.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum DriveError {
    /// The app asked to exit during a step, with this exit code (0 for success).
    AppExited {
        /// The frame the exit was requested on.
        frame: u64,
        /// The exit code the app asked for.
        code: u8,
    },
    /// A `step_until` condition still did not hold after `max_frames` steps.
    NeverHeld {
        /// The steps taken before giving up.
        max_frames: u32,
        /// Where the call that gave up was made, so a reader can tell several waits apart.
        /// A helper that waits for its caller marks itself `#[track_caller]` to name its
        /// caller's line instead of its own.
        caller: &'static std::panic::Location<'static>,
    },
    /// The app has no renderer, so it cannot take shots.
    NoRenderer,
    /// The app was not built with [`crate::headless`], so it has no offscreen image to
    /// take shots of.
    NotHeadless,
    /// The app was built with [`crate::headless`] but has no primary window, so it has no
    /// offscreen image to take shots of.
    NoWindow,
    /// No step has rendered a frame yet, so there is nothing to take a shot of.
    NothingRendered,
    /// The GPU did not return a shot's image within this long.
    ShotTimeout(Duration),
    /// The frame a shot would show drew without some render pipeline the game queued, so
    /// the shot would miss what it draws. Bevy does not say which pipelines a frame used,
    /// so every pipeline the game queued counts.
    /// [`ShotOptions::undrawn`](crate::ShotOptions::undrawn) takes the shot anyway.
    Undrawn {
        /// Pipelines still waiting for a shader file to load or to compile. A later step
        /// draws with them, which [`Driver::step_until_drawn`](crate::Driver::step_until_drawn)
        /// waits for.
        waiting: usize,
        /// Why each shader that failed to compile failed, once per error, as Bevy's shader
        /// compiler says. Bevy does not try such a shader again, so every later frame
        /// lacks what it draws.
        failed: Vec<String>,
    },
    /// Reading or writing a file failed.
    Io(String),
    /// A client of [`crate::serve`] asked for something this game's birdwatch was built
    /// without the cargo feature for.
    FeatureDisabled {
        /// The feature, such as `picking`.
        feature: &'static str,
        /// What the request needed it for, such as `point`.
        needed_for: &'static str,
    },
    /// A client of [`crate::serve`] sent a request, or a part of one, from a newer
    /// protocol release than this game's birdwatch knows.
    UnsupportedRequest(String),
    /// No key has this name, as a client of [`crate::serve`] named it.
    UnknownKey(String),
    /// No entity matched the selector.
    NoMatch {
        /// The selector, as text.
        selector: String,
        /// Entities of the kind the selector looks for, with any value, so a reader sees
        /// what it could have matched. At most 50 are listed.
        candidates: Vec<Candidate>,
    },
    /// Several entities matched a selector an action needs one match for.
    Ambiguous {
        /// The selector, as text.
        selector: String,
        /// How many entities it matched.
        count: usize,
        /// The entities it matched. At most 50 are listed.
        matches: Vec<Candidate>,
    },
    /// The app has no probe of this name.
    UnknownProbe {
        /// The name asked for.
        name: String,
        /// The names the app registered, in registration order.
        known: Vec<String>,
    },
    /// A driver was built with no recording format to write.
    NoRecordingFormat,
    /// A driver was built with a window of 0 pixels on a side, from
    /// [`DriverBuilder::window`](crate::DriverBuilder::window), with a scale factor that
    /// is not a finite number above 0, from
    /// [`DriverBuilder::scale_factor`](crate::DriverBuilder::scale_factor), or with a
    /// window whose physical size is past the GPU's largest texture side. It says which.
    BadWindow(String),
    /// A recording was started while another was running.
    AlreadyRecording,
    /// A recording was stopped while none was running.
    NotRecording,
    /// A recording would write only sound, such as the WAV alone, and the app plays none
    /// through birdwatch's mixer.
    NoSound,
    /// A lockstep recording was started whose first view's recording formats write a
    /// picture, which stitches every view's frames, and this view's driver records in
    /// formats that write none, so it would keep no frames.
    ViewKeepsNoFrames {
        /// The driver's index in the lockstep.
        driver: usize,
    },
    /// A client of [`crate::serve`] asked for a frame time that no `Duration` holds, such
    /// as a negative one.
    BadFrameTime {
        /// The frame time asked for, in seconds.
        seconds: f64,
    },
    /// The selected entity has no position on screen to point at.
    OffScreen {
        /// The selector, as text.
        selector: String,
    },    /// A crop holds no pixel, or a region crop reaches past the shot.
    BadCrop {
        /// The region the crop asked for, in pixels of the shot.
        region: URect,
        /// The shot's width and height.
        shot: UVec2,
    },
    /// A finger was put down on the touch screen while it was already down.
    FingerAlreadyDown {
        /// The finger's id.
        id: u64,
    },
    /// A finger was moved or lifted while it was not down.
    FingerNotDown {
        /// The finger's id.
        id: u64,
    },
    /// A finger that had a picking touch pointer was put down again after a lift that no
    /// step has run since. Picking, or the driver when the game has turned touch off,
    /// retires the lifted finger's pointer at the end of the next step, so the id is free
    /// only after it.
    FingerLifting {
        /// The finger's id.
        id: u64,
    },
    /// Enlarging a shot would make it larger than 16384 pixels on a side.
    ScaleTooLarge {
        /// The width and height of what was kept of the shot.
        size: UVec2,
        /// The scale asked for.
        scale: u32,
    },
}

impl std::fmt::Display for DriveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AppExited { frame, code } => write!(f, "the app exited with code {code} at frame {frame}"),
            Self::NeverHeld { max_frames, caller } => write!(f, "the condition passed at {caller} did not hold within {max_frames} frames"),
            Self::NoRenderer => write!(f, "the app has no renderer, so it cannot take shots"),
            Self::NotHeadless => write!(f, "the app was not built with headless(), so it has no offscreen image to take shots of"),
            Self::NoWindow => write!(f, "the app has no primary window, so it has nothing to take shots of"),
            Self::NothingRendered => write!(f, "no frame has rendered yet; step once before taking a shot"),
            Self::ShotTimeout(after) => write!(f, "the GPU returned no shot within {after:?}"),
            Self::Undrawn { waiting, failed } => {
                write!(f, "the frame drew without some of its render pipelines, so a shot would miss what they draw")?;
                if *waiting > 0 { write!(f, "; {waiting} still waited for a shader file or compiled, which step_until_drawn waits for")?; }
                if !failed.is_empty() { write!(f, "; {} shader(s) failed to compile, and no later frame will have them:\n{}", failed.len(), failed.join("\n"))?; }
                write!(f, "\nShotOptions::undrawn(), or --undrawn on the command line, takes the shot anyway")
            }
            Self::Io(why) => write!(f, "{why}"),
            Self::FeatureDisabled { feature, needed_for } => write!(f, "this game's birdwatch was built without the `{feature}` feature, so it cannot {needed_for}"),
            Self::UnsupportedRequest(what) => write!(f, "this game's birdwatch does not know {what}; update bevy_birdwatch to the command line's release"),
            Self::UnknownKey(name) => write!(f, "no key named {name:?}; name a KeyCode variant such as KeyW, Space, or ArrowLeft"),
            Self::NoMatch { selector, candidates } => write!(f, "nothing matches {selector}; candidates: {}", list(candidates)),
            Self::Ambiguous { selector, count, matches } => write!(f, "{count} entities match {selector}: {}", list(matches)),
            Self::UnknownProbe { name, known } => write!(f, "no probe named {name:?}. The app has {known:?}"),
            Self::NoRecordingFormat => write!(f, "a driver needs at least one recording format"),
            Self::BadWindow(why) => write!(f, "{why}"),
            Self::AlreadyRecording => write!(f, "a recording is already running"),
            Self::NotRecording => write!(f, "no recording is running"),
            Self::NoSound => write!(f, "the app plays no sound through birdwatch, so a recording that writes only sound has nothing to keep; build the app with headless() from plugins that hold Bevy's AudioPlugin, or record a picture format too"),
            Self::ViewKeepsNoFrames { driver } => write!(f, "lockstep driver {driver} records in formats that write no picture, so it keeps no frames for the stitched recording; give it a picture format such as RecordingFormat::AnimatedPng, or record the first view in sound formats only"),
            Self::BadFrameTime { seconds } => write!(f, "{seconds} s is no frame time; give 0 or more seconds, such as 0.001"),
            Self::OffScreen { selector } => write!(f, "{selector} does not show on screen"),
            Self::BadCrop { region, shot } => {
                let what = if region.is_empty() { "holds no pixel of" } else { "reaches past" };
                write!(f, "the crop {},{},{}x{} {what} the {}x{} shot", region.min.x, region.min.y, region.width(), region.height(), shot.x, shot.y)
            }
            Self::FingerAlreadyDown { id } => write!(f, "finger {id} is already down; lift it with touch({id}).up() first"),
            Self::FingerNotDown { id } => write!(f, "finger {id} is not down; put it down with touch({id}).down(...) first"),
            Self::FingerLifting { id } => write!(f, "finger {id} was lifted since the last step, which retires its touch pointer; step once before putting it down again, or use another id"),
            Self::ScaleTooLarge { size, scale } => {
                write!(f, "enlarging the {}x{} shot {scale} times would make it larger than {} pixels on a side", size.x, size.y, crate::crop::MAX_SIDE)
            }
        }
    }
}

impl std::error::Error for DriveError {}

/// `candidates` as one line, each with what identifies it and where it shows.
fn list(candidates: &[Candidate]) -> String {
    if candidates.is_empty() { return "none".into(); }
    let one = |c: &Candidate| {
        let mut parts = vec![format!("{}", c.entity)];
        if let Some(id) = &c.test_id { parts.push(format!("id:{id:?}")); }
        if let Some(name) = &c.name { parts.push(format!("name:{name:?}")); }
        if let Some(text) = &c.text { parts.push(format!("text:{text:?}")); }
        if let Some(at) = c.position { parts.push(format!("at ({:.0}, {:.0})", at.x, at.y)); }
        parts.join(" ")
    };
    candidates.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// The error for a file at `path` that could not be written.
pub(crate) fn cannot_write(path: &std::path::Path, e: impl std::fmt::Display) -> DriveError {
    DriveError::Io(format!("cannot write {}: {e}", path.display()))
}
