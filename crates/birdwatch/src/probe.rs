//! Probes: named readings of game state as text that the report follows over a driven
//! run.

use std::collections::HashMap;
#[cfg(feature = "serve")]
use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::{DriveError, Driver};

/// The function a probe reads its value with.
type ProbeRead = Box<dyn Fn(&World) -> String + Send + Sync>;

/// One registered probe.
struct Probe {
    name: String,
    read: ProbeRead,
}

/// The probes an app registered, in registration order.
#[derive(Resource, Default)]
struct Probes(Vec<Probe>);

impl Probes {
    fn get(&self, name: &str) -> Option<&Probe> {
        self.0.iter().find(|probe| probe.name == name)
    }
}

/// Registers probes on a Bevy `App`.
pub trait AddProbe {
    /// Registers the probe `name`, read as text by `read`. A driver reads every probe
    /// when it is built and once a step, and its report records each change with its
    /// frame, so `read` must be cheap. It can run before the resources it reads exist, so
    /// it must not panic then. Registering a name again replaces the earlier probe.
    fn add_probe(&mut self, name: &str, read: impl Fn(&World) -> String + Send + Sync + 'static) -> &mut Self;
}

impl AddProbe for App {
    fn add_probe(&mut self, name: &str, read: impl Fn(&World) -> String + Send + Sync + 'static) -> &mut Self {
        let mut probes = self.world_mut().get_resource_or_init::<Probes>();
        let read: ProbeRead = Box::new(read);
        match probes.0.iter_mut().find(|probe| probe.name == name) {
            Some(existing) => existing.read = read,
            None => probes.0.push(Probe { name: name.to_string(), read }),
        }
        self
    }
}

/// The probe `name`'s value in `world` now, none when the app has no such probe.
#[cfg(feature = "serve")]
pub(crate) fn read(world: &World, name: &str) -> Option<String> {
    world.get_resource::<Probes>()?.get(name).map(|probe| (probe.read)(world))
}

/// Every probe's value in `world` now, by name.
#[cfg(feature = "serve")]
pub(crate) fn read_all(world: &World) -> BTreeMap<String, String> {
    world.get_resource::<Probes>().map_or_else(BTreeMap::new, |probes| probes.0.iter().map(|probe| (probe.name.clone(), (probe.read)(world))).collect())
}

/// Each probe's value as last read, so a driver records only changes.
#[derive(Default)]
pub(crate) struct ProbeReadings(HashMap<String, String>);

impl ProbeReadings {
    /// Reads every probe `world` has, and returns the ones whose value changed since the
    /// last reading, with their new values, in registration order.
    pub(crate) fn changes(&mut self, world: &World) -> Vec<(String, String)> {
        let Some(probes) = world.get_resource::<Probes>() else { return Vec::new() };
        let mut changed = Vec::new();
        for probe in &probes.0 {
            let value = (probe.read)(world);
            if self.0.get(&probe.name) != Some(&value) {
                self.0.insert(probe.name.clone(), value.clone());
                changed.push((probe.name.clone(), value));
            }
        }
        changed
    }
}

impl Driver {
    /// Reads the probe `name` now. The report records the call, but not the value as a
    /// change, since the driver reads every probe after each step anyway. Fails with the
    /// registered names when the app has no probe of that name.
    pub fn probe(&mut self, name: &str) -> Result<String, DriveError> {
        self.call(|| format!("probe({name:?})"), |driver| {
            let world = driver.app.world();
            let probes = world.get_resource::<Probes>();
            match probes.and_then(|probes| probes.get(name)) {
                Some(probe) => Ok((probe.read)(world)),
                None => Err(DriveError::UnknownProbe { name: name.to_string(), known: probes.map_or_else(Vec::new, |p| p.0.iter().map(|probe| probe.name.clone()).collect()) }),
            }
        })
    }

    /// Reads every probe and records in the report each one whose value changed since the
    /// last reading, at the current frame.
    pub(crate) fn read_probes(&mut self) {
        let changes = self.probe_readings.changes(self.app.world());
        let mut report = self.report();
        for (probe, value) in changes { report.probe_changed(self.frame(), probe, value); }
    }
}
