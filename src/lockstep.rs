//! Lockstep: several drivers stepped together in a fixed order, such as a server and its
//! clients.

use std::ops::{Deref, DerefMut, Index};

use crate::{driver::step_until, DriveError, Driver, Link};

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
pub struct Lockstep {
    drivers: Vec<Driver>,
    links: Vec<Link>,
}

impl Lockstep {
    /// Groups `drivers` to step together, in the order given. Nothing steps yet.
    pub fn new(drivers: impl IntoIterator<Item = Driver>) -> Self {
        Self { drivers: drivers.into_iter().collect(), links: Vec::new() }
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
    pub fn step_until(&mut self, max_frames: u32, mut condition: impl FnMut(&[Driver]) -> bool) -> Result<u32, DriveError> {
        self.as_one_call(|| format!("lockstep step_until({max_frames})"), |lockstep| step_until(lockstep, max_frames, |lockstep| condition(&lockstep.drivers), Lockstep::step_frame))
    }

    /// Lends out driver `index`, so any call on it keeps the lockstep in step: each frame
    /// it steps, such as the three of a click, advances every driver one frame, in order.
    /// The other drivers record the loan as one call, `lockstep driver(index)`, failed
    /// when any driver's step failed. Dropping the loan returns the driver.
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

    /// One frame of every driver, in order, with the links pumped around them.
    fn step_frame(&mut self) -> Result<(), DriveError> {
        begin_frame(&mut self.links);
        step_each(&mut self.drivers, &mut self.links)
    }

    /// Runs `body` as one call in every driver's report.
    fn as_one_call<T>(&mut self, name: impl Fn() -> String, body: impl FnOnce(&mut Self) -> Result<T, DriveError>) -> Result<T, DriveError> {
        for driver in &mut self.drivers { driver.begin_call(&name); }
        let result = body(self);
        for driver in &mut self.drivers { driver.end_call(result.as_ref().err()); }
        result
    }
}

/// One driver of a [`Lockstep`], lent out by [`Lockstep::driver`]. It derefs to the
/// [`Driver`], and while it lives every frame the driver steps advances every driver of
/// the lockstep one frame, in lockstep order. Dropping it returns the driver.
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
        let failed = peers.failed.take();
        for peer in peers.iter_mut() { peer.end_call(failed.as_ref()); }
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
    /// The first step that failed during the loan, which fails the loan's call in the
    /// peers' reports, as a failed step fails [`Lockstep::step`] in every report.
    failed: Option<DriveError>,
}

impl Peers {
    /// Steps the drivers before `lent`, `lent` itself, and the drivers after it, one
    /// frame each, with the links pumped around them.
    pub(crate) fn step_around(&mut self, lent: &mut Driver) -> Result<(), DriveError> {
        begin_frame(&mut self.links);
        let result = step_each(&mut self.before, &mut self.links)
            .and_then(|()| lent.step_frame())
            .map(|()| pump(&mut self.links))
            .and_then(|()| step_each(&mut self.after, &mut self.links));
        if let Err(error) = &result { self.failed.get_or_insert_with(|| error.clone()); }
        result
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = &mut Driver> {
        self.before.iter_mut().chain(self.after.iter_mut())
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

impl Index<usize> for Lockstep {
    type Output = Driver;

    fn index(&self, index: usize) -> &Driver {
        &self.drivers[index]
    }
}
