//! Drive a Bevy game one frame at a time without a window, read its world with the
//! game's own types, and take shots of what it shows.
//!
//! A game builds its app from a plugin group, and a test passes it
//! [`headless`]`(DefaultPlugins.build(), default())` before handing the app to
//! [`Driver::new`]. The second argument is the game's `RenderPlugin`, and `default()` for a
//! game that sets none.

#![warn(missing_docs)]
// Marks each item docs.rs shows with the cargo feature it needs.
#![cfg_attr(docsrs, feature(doc_cfg))]

mod burst;
mod crop;
mod driver;
mod error;
mod font;
#[cfg(feature = "gamepad")]
mod gamepad;
mod headless;
mod input;
mod link;
mod lockstep;
mod mouse;
mod net;
mod out;
mod point;
#[cfg(feature = "picking")]
mod pointer;
mod probe;
mod record;
mod report;
mod select;
#[cfg(feature = "serve")]
mod serve;
mod shot;
#[cfg(feature = "audio")]
mod sound;
mod touch;
mod watchdog;

pub use crop::{Crop, ShotOptions};
pub use driver::{Driver, DriverBuilder};

/// `mutex`'s guard, also when a panic poisoned it. A run that panicked is the one whose
/// report, sounds, and folders are most worth keeping, so the state stays readable.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub use error::DriveError;
pub use headless::headless;
pub use input::Keyboard;
pub use mouse::Mouse;
pub use touch::Finger;
pub use link::{Link, LinkBuilder};
pub use lockstep::{Lockstep, LockstepDriver};
pub use net::free_udp_address;
#[cfg(feature = "gamepad")]
pub use gamepad::{GamepadInput, VirtualGamepad};
pub use point::Point;
pub use probe::AddProbe;
pub use record::RecordingFormat;
pub use select::{Candidate, Select, TestId};
#[cfg(feature = "audio")]
pub use sound::{AddRecordedAudioSource, RecordedAudioSink};
#[cfg(feature = "serve")]
pub use serve::{serve, serving};
/// Which pixels differ between two shots, the comparison `birdwatch diff` prints, so a
/// test can check that an action changed only the region it should.
pub use birdwatch_diff as diff;
