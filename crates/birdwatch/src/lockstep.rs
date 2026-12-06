//! Lockstep: several drivers stepped together in a fixed order, such as a server and its
//! clients.

use std::ops::{Deref, DerefMut, Index};

use std::path::PathBuf;

use crate::{driver::{run_call, step_until, CallEnd, CallTarget}, record, shot, DriveError, Driver, Link, RecordingFormat};

/// Several drivers stepped together: each step advances every driver one frame, in the
/// order they were given, so a server given first runs each frame before its clients do.
/// Indexing reads each driver between steps. [`Lockstep::driver`] lends one out for
/// input, shots, and any call that steps, and keeps every driver in step while it does.
/// An index out of range panics, as a slice's does.
///
/// Each driver keeps its own frame time, so drivers with different frame times advance
/// their game time differently per lockstep step. Each keeps its own folder and report,
/// and records a lockstep's steps as one call, such as `lockstep step(4)`, failed in
/// every report when one driver's step failed.
///
/// A lockstep pumps its [`Link`]s at the start of each frame and after every driver's
/// step, so the network conditions they simulate count in its frames.
#[derive(Debug)]
pub struct Lockstep {
    drivers: Vec<Driver>,
    links: Vec<Link>,
    recording: Option<LockstepRecording>,
}

/// A stitched recording in progress: its name, and the drivers it records, by index.
#[derive(Debug)]
struct LockstepRecording {
    name: String,
    views: Vec<usize>,
}

impl Lockstep {
    /// Groups `drivers` to step together, in the order given. Nothing steps yet.
    pub fn new(drivers: impl IntoIterator<Item = Driver>) -> Self {
        Self { drivers: drivers.into_iter().collect(), links: Vec::new(), recording: None }
    }

    /// Adds `link` for the lockstep to pump with every frame. Clients reach the server
    /// through it by connecting to its [`Link::address`].
    pub fn with_link(mut self, link: Link) -> Self {
        self.links.push(link);
        self
    }

    /// How many drivers step together.
    pub fn len(&self) -> usize {
        self.drivers.len()
    }

    /// Whether no drivers step together.
    pub fn is_empty(&self) -> bool {
        self.drivers.is_empty()
    }

    /// Advances every driver `n` frames, one frame of each driver at a time, in order.
    /// Fails as [`Driver::step`] does for the first driver whose step fails, which leaves
    /// the drivers after it one frame behind.
    pub fn step(&mut self, n: u32) -> Result<&mut Self, DriveError> {
        self.as_one_call(|| format!("lockstep step({n})"), |lockstep| {
            for _ in 0..n { lockstep.step_frame()?; }
            Ok(())
        })?;
        Ok(self)
    }

    /// Steps the drivers together until `condition` holds over all of them, and returns
    /// how many steps that took, 0 when it already holds. The condition reads the drivers
    /// without stepping them, so the lockstep stays in step. Fails after `max_frames`
    /// steps without it holding, and when a step fails as [`Lockstep::step`] can.
    #[track_caller]
    pub fn step_until(&mut self, max_frames: u32, mut condition: impl FnMut(&[Driver]) -> bool) -> Result<u32, DriveError> {
        let caller = std::panic::Location::caller();
        self.as_one_call(|| format!("lockstep step_until({max_frames})"), |lockstep| step_until(lockstep, max_frames, caller, |lockstep| condition(&lockstep.drivers), Lockstep::step_frame))
    }

    /// Lends out driver `index`, so any call on it keeps the lockstep in step: each frame
    /// it steps, such as the three of a click, advances every driver one frame, in order.
    /// The other drivers record the loan as one call, `lockstep driver(index)`, failed
    /// when any driver's step failed, or with `panicked` when a panic unwound through one
    /// of the loan's steps or the loan drops while a panic unwinds. Dropping the loan
    /// returns the driver.
    ///
    /// Panics when `index` is out of range, as a slice's index does.
    pub fn driver(&mut self, index: usize) -> LockstepDriver<'_> {
        let count = self.drivers.len();
        assert!(index < count, "lockstep driver {index} is out of range for {count} drivers");
        let after = self.drivers.split_off(index + 1);
        let mut driver = self.drivers.pop().expect("the index is in range");
        let before = std::mem::take(&mut self.drivers);
        let links = std::mem::take(&mut self.links);
        let mut peers = Peers { before, after, links, failed: None };
        for peer in peers.iter_mut() { peer.begin_call(|| format!("lockstep driver({index})")); }
        driver.peers = Some(peers);
        LockstepDriver { lockstep: self, driver: Some(driver) }
    }

    /// Starts recording as `name` on every driver with a renderer, from the same frame, for
    /// [`Lockstep::stop_recording`] to stitch into one video. Drivers without one, such
    /// as a dedicated server, are left out.
    ///
    /// Fails while a lockstep recording runs, when no driver has a renderer, with
    /// [`DriveError::ViewKeepsNoFrames`] when the first recorded driver's formats write a
    /// picture and another's write none, so it would keep no frames to stitch, and when a
    /// driver's recording cannot start, as [`Driver::start_recording`] fails. In each case
    /// none starts.
    pub fn start_recording(&mut self, name: &str) -> Result<&mut Self, DriveError> {
        self.as_one_call(|| format!("lockstep start_recording({name:?})"), |lockstep| {
            if lockstep.recording.is_some() { return Err(DriveError::AlreadyRecording); }
            let views: Vec<usize> = (0..lockstep.drivers.len()).filter(|&i| shot::check_renderer(&lockstep.drivers[i].app) != Err(DriveError::NoRenderer)).collect();
            if views.is_empty() { return Err(DriveError::NoRenderer); }
            // The stitched recording writes the first view's formats, and a picture in them
            // reads every view's frames, which a view whose own formats write no picture
            // never keeps. The stop found that only after every view had recorded.
            if RecordingFormat::keep_frames(&lockstep.drivers[views[0]].recording_formats) {
                let frameless = views.iter().find(|&&view| !RecordingFormat::keep_frames(&lockstep.drivers[view].recording_formats));
                if let Some(&driver) = frameless { return Err(DriveError::ViewKeepsNoFrames { driver }); }
            }
            for (started, &view) in views.iter().enumerate() {
                if let Err(error) = lockstep.drivers[view].start_recording(name) {
                    // Dropping a recording removes its scratch file.
                    for &earlier in &views[..started] { lockstep.drivers[earlier].recording = None; }
                    return Err(error);
                }
            }
            lockstep.recording = Some(LockstepRecording { name: name.to_string(), views });
            Ok(())
        })?;
        Ok(self)
    }

    /// Stops the lockstep recording and writes it as one video into the first driver's
    /// folder, as `<name>` in the formats of the first driver recorded, and returns the
    /// paths written. The views sit in lockstep order in a grid as near square as fits
    /// them, side by side for two, each centred in a cell the size of the largest, with a
    /// 2-pixel line between cells. Once any recorded driver has a
    /// [name](crate::DriverBuilder::name), each view gets a 24-pixel bar above it with its
    /// name, or `driver <index>` for a driver without one. The video ends with the shortest view, which only
    /// differs after a failed step. Its sound, in formats that carry sound, is the first
    /// recorded driver's, since mixing several players' would repeat the sounds they
    /// share. No driver writes a file of its own.
    ///
    /// Fails when no lockstep recording runs, when a driver's recording was stopped on its
    /// own, or when a file cannot be written. The recording ends either way.
    pub fn stop_recording(&mut self) -> Result<Vec<PathBuf>, DriveError> {
        self.as_one_call(|| "lockstep stop_recording()".into(), Lockstep::finish_recording)
    }

    /// Ends the lockstep recording and writes its stitched video.
    fn finish_recording(&mut self) -> Result<Vec<PathBuf>, DriveError> {
        let LockstepRecording { name, views } = self.recording.take().ok_or(DriveError::NotRecording)?;
        let mut parts = Vec::new();
        for &view in &views {
            let recording = self.drivers[view].recording.take().ok_or(DriveError::NotRecording);
            parts.push(recording.and_then(record::Recording::into_frames));
        }
        let parts = parts.into_iter().collect::<Result<Vec<_>, _>>()?;
        let first = &self.drivers[views[0]];
        let formats = first.recording_formats.clone();
        let named = views.iter().any(|&view| self.drivers[view].name.is_some());
        let labels: Option<Vec<String>> = named.then(|| views.iter().map(|&view| self.drivers[view].name.clone().unwrap_or_else(|| format!("driver {view}"))).collect());
        let mut files = Vec::new();
        let written = record::write_stitched(&name, parts, labels.as_deref(), self.drivers[0].out(), &formats, &mut files);
        self.drivers[0].note_files(&files);
        written.map(|()| files)
    }

    /// One frame of every driver, in order, with the links pumped around them.
    fn step_frame(&mut self) -> Result<(), DriveError> {
        begin_frame(&mut self.links);
        step_each(&mut self.drivers, &mut self.links)
    }

    /// Runs `body` as one call in every driver's report.
    fn as_one_call<T>(&mut self, name: impl Fn() -> String, body: impl FnOnce(&mut Self) -> Result<T, DriveError>) -> Result<T, DriveError> {
        run_call(self, name, body)
    }
}

impl CallTarget for Lockstep {
    fn drivers(&mut self) -> &mut [Driver] {
        &mut self.drivers
    }
}

/// One driver of a [`Lockstep`], lent out by [`Lockstep::driver`]. It derefs to the
/// [`Driver`], and while it lives every frame the driver steps advances every driver of
/// the lockstep one frame, in lockstep order. Dropping it returns the driver.
#[derive(Debug)]
pub struct LockstepDriver<'a> {
    lockstep: &'a mut Lockstep,
    /// The lent driver, until the loan drops and returns it.
    driver: Option<Driver>,
}

impl Deref for LockstepDriver<'_> {
    type Target = Driver;

    fn deref(&self) -> &Driver {
        self.driver.as_ref().expect("a loan holds its driver until it drops")
    }
}

impl DerefMut for LockstepDriver<'_> {
    fn deref_mut(&mut self) -> &mut Driver {
        self.driver.as_mut().expect("a loan holds its driver until it drops")
    }
}

/// Returns the driver to its place, also when a panic unwinds, so the lockstep keeps
/// every driver.
impl Drop for LockstepDriver<'_> {
    fn drop(&mut self) {
        let Some(mut driver) = self.driver.take() else { return };
        let Some(mut peers) = driver.peers.take() else { return };
        // A panic outside the loan's steps, such as in a lent driver's `step_until`
        // condition or the test's own assertion, is known here only as the unwind that drops
        // the loan, which ends the loan's call as one the panic ended.
        let failed = peers.failed.take();
        let end = match &failed {
            _ if std::thread::panicking() => CallEnd::Panicked,
            Some(StepFailure::Panicked) => CallEnd::Panicked,
            Some(StepFailure::Error(error)) => CallEnd::Returned(Some(error)),
            None => CallEnd::Returned(None),
        };
        for peer in peers.iter_mut() { peer.end_call(end); }
        let Peers { mut before, after, links, .. } = peers;
        before.push(driver);
        before.extend(after);
        self.lockstep.drivers = before;
        self.lockstep.links = links;
    }
}

/// The drivers of a lockstep around one it lent out, which step with each of its frames.
pub(crate) struct Peers {
    before: Vec<Driver>,
    after: Vec<Driver>,
    links: Vec<Link>,
    /// How the first step that failed during the loan failed, which fails the loan's call
    /// in the peers' reports, as a failed step fails [`Lockstep::step`] in every report.
    failed: Option<StepFailure>,
}

/// How a step of a loan failed.
enum StepFailure {
    /// The step returned this error.
    Error(DriveError),
    /// A panic unwound through the step.
    Panicked,
}

impl Peers {
    /// Steps the drivers before `lent`, `lent` itself, and the drivers after it, one
    /// frame each, with the links pumped around them.
    pub(crate) fn step_around(&mut self, lent: &mut Driver) -> Result<(), DriveError> {
        let Peers { before, after, links, failed } = self;
        // The test may catch a panic from a game system here and keep the loan, so the loan
        // notes the panic as the step unwinds rather than only when the loan drops.
        let mut step = StepScope { failed, running: true };
        begin_frame(links);
        let result = step_each(before, links)
            .and_then(|()| lent.step_frame())
            .map(|()| pump(links))
            .and_then(|()| step_each(after, links));
        step.running = false;
        if let Err(error) = &result { step.failed.get_or_insert_with(|| StepFailure::Error(error.clone())); }
        result
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = &mut Driver> {
        self.before.iter_mut().chain(self.after.iter_mut())
    }
}

/// Notes in a loan's peers that a panic unwound through one of the loan's steps.
struct StepScope<'a> {
    failed: &'a mut Option<StepFailure>,
    /// Whether the step still runs. Only a panic unwinding through the step drops the
    /// scope while it does.
    running: bool,
}

impl Drop for StepScope<'_> {
    fn drop(&mut self) {
        if self.running { self.failed.get_or_insert(StepFailure::Panicked); }
    }
}

/// One frame of each of `drivers`, in order, pumping `links` after each, so what a driver
/// sends with no delay reaches the drivers after it in the same frame, as it would
/// without a link.
fn step_each(drivers: &mut [Driver], links: &mut [Link]) -> Result<(), DriveError> {
    drivers.iter_mut().try_for_each(|driver| {
        driver.step_frames(1)?;
        pump(links);
        Ok(())
    })
}

/// Starts a lockstep frame on every link.
fn begin_frame(links: &mut [Link]) {
    links.iter_mut().for_each(Link::begin_frame);
}

/// Relays what every link has due.
fn pump(links: &mut [Link]) {
    links.iter_mut().for_each(Link::pump);
}

/// Writes a lockstep recording still running, so its frames are not lost, before the
/// drivers drop and would each write their own.
impl Drop for Lockstep {
    fn drop(&mut self) {
        if self.recording.is_none() { return; }
        if let Err(e) = self.finish_recording() { bevy::log::warn!("cannot write the lockstep recording: {e}"); }
    }
}

impl Index<usize> for Lockstep {
    type Output = Driver;

    fn index(&self, index: usize) -> &Driver {
        &self.drivers[index]
    }
}
