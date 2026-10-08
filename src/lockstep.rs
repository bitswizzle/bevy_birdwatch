//! Lockstep: several drivers stepped together in a fixed order, such as a server and its
//! clients.

use std::ops::{Index, IndexMut};

use crate::{driver::step_until, DriveError, Driver};

/// Several drivers stepped together: each step advances every driver one frame, in the
/// order they were given, so a server given first runs each frame before its clients do.
/// Indexing reaches each driver for input, shots, and world access between steps, and an
/// index out of range panics, as a slice's does.
///
/// Each driver keeps its own frame time, so drivers with different frame times advance
/// their game time differently per lockstep step. Each keeps its own folder and report,
/// and records a lockstep's steps as one call, such as `lockstep step(4)`, failed in
/// every report when one driver's step failed.
pub struct Lockstep {
    drivers: Vec<Driver>,
}

impl Lockstep {
    /// Groups `drivers` to step together, in the order given. Nothing steps yet.
    pub fn new(drivers: impl IntoIterator<Item = Driver>) -> Self {
        Self { drivers: drivers.into_iter().collect() }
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
        self.as_one_call(|| format!("lockstep step({n})"), |drivers| {
            for _ in 0..n { step_each(drivers)?; }
            Ok(())
        })?;
        Ok(self)
    }

    /// Steps the drivers together until `condition` holds over all of them, and returns
    /// how many steps that took, 0 when it already holds. The condition reads the drivers
    /// without stepping them, so the lockstep stays in step. Fails after `max_frames`
    /// steps without it holding, and when a step fails as [`Lockstep::step`] can.
    pub fn step_until(&mut self, max_frames: u32, mut condition: impl FnMut(&[Driver]) -> bool) -> Result<u32, DriveError> {
        self.as_one_call(|| format!("lockstep step_until({max_frames})"), |drivers| step_until(drivers, max_frames, |drivers| condition(drivers), step_each))
    }

    /// Runs `body` as one call in every driver's report.
    fn as_one_call<T>(&mut self, name: impl Fn() -> String, body: impl FnOnce(&mut [Driver]) -> Result<T, DriveError>) -> Result<T, DriveError> {
        for driver in &mut self.drivers { driver.begin_call(&name); }
        let result = body(&mut self.drivers);
        for driver in &mut self.drivers { driver.end_call(result.as_ref().err()); }
        result
    }
}

/// One frame of every driver, in order.
fn step_each(drivers: &mut [Driver]) -> Result<(), DriveError> {
    drivers.iter_mut().try_for_each(|driver| driver.step_frames(1))
}

impl Index<usize> for Lockstep {
    type Output = Driver;

    fn index(&self, index: usize) -> &Driver {
        &self.drivers[index]
    }
}

impl IndexMut<usize> for Lockstep {
    fn index_mut(&mut self, index: usize) -> &mut Driver {
        &mut self.drivers[index]
    }
}
