use std::time::Duration;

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
    /// A `step_until` predicate still did not hold after `max_frames` steps.
    NeverHeld {
        /// The steps taken before giving up.
        max_frames: u32,
    },
    /// The app has no renderer, so it cannot take shots.
    NoRenderer,
    /// The app was not built with [`crate::headless`], so it has no offscreen image to
    /// take shots of.
    NotHeadless,
    /// The GPU did not return a shot's image within this long.
    ShotTimeout(Duration),
    /// Reading or writing a file failed.
    Io(String),
}

impl std::fmt::Display for DriveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AppExited { frame, code } => write!(f, "the app exited with code {code} at frame {frame}"),
            Self::NeverHeld { max_frames } => write!(f, "the condition did not hold within {max_frames} frames"),
            Self::NoRenderer => write!(f, "the app has no renderer, so it cannot take shots"),
            Self::NotHeadless => write!(f, "the app was not built with headless(), so it has no offscreen image to take shots of"),
            Self::ShotTimeout(after) => write!(f, "the GPU returned no shot within {after:?}"),
            Self::Io(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for DriveError {}
