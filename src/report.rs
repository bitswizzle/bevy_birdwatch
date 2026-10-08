//! The report of a driven run, written to `report.json` in the driver's folder.

use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

use serde::Serialize;

/// What the report holds while the run goes on. Field order is the JSON's order, and the
/// summary comes first because agents read it first.
#[derive(Serialize, Default, Debug)]
pub(crate) struct Report {
    pub(crate) summary: Summary,
    /// Every call made on the driver, in order.
    pub(crate) calls: Vec<Call>,
    /// The wall time of every step in milliseconds, in step order.
    pub(crate) step_ms: Vec<f32>,
    /// The call running now and the frame it started on, for the watchdog to name.
    #[serde(skip)]
    pub(crate) running: Option<(String, u64)>,
}

#[derive(Serialize, Default, Debug)]
pub(crate) struct Summary {
    pub(crate) result: Outcome,
    pub(crate) frames: u64,
    /// The last call that returned an error.
    pub(crate) failed_call: Option<Call>,
    /// Files the driver wrote, besides the report.
    pub(crate) files: Vec<String>,
}

/// How a driven run ended, as the summary's `result`.
#[derive(Serialize, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Outcome {
    /// Every call succeeded.
    #[default]
    Ok,
    /// A call returned an error, which the test may have expected.
    Error,
    /// The driver dropped while its thread panicked, such as a failed assertion.
    Panicked,
    /// A step hung and the watchdog aborted the process.
    Watchdog,
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct Call {
    /// The call as written, such as `step(3)`.
    pub(crate) call: String,
    /// The frame the call started on.
    pub(crate) frame: u64,
    pub(crate) error: Option<String>,
}

impl Report {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records the running call as finished, failed with `error` when it has one.
    pub(crate) fn finish_running(&mut self, error: Option<String>) {
        let Some((call, frame)) = self.running.take() else { return };
        let call = Call { call, frame, error };
        if call.error.is_some() {
            if self.summary.result == Outcome::Ok { self.summary.result = Outcome::Error; }
            self.summary.failed_call = Some(call.clone());
        }
        self.calls.push(call);
    }

    /// Marks the run as ended by a hung step: the running call fails with `why`, and the
    /// summary names it.
    pub(crate) fn mark_hung(&mut self, why: String) {
        self.finish_running(Some(why));
        self.summary.result = Outcome::Watchdog;
    }

    /// Marks the run as ended by a panic.
    pub(crate) fn mark_panicked(&mut self) {
        self.summary.result = Outcome::Panicked;
    }

    /// Writes the report as `report.json` in `folder`. A report that cannot be written is
    /// logged, since the run it describes already happened.
    pub(crate) fn write(&self, folder: &Path) {
        let path = folder.join("report.json");
        match serde_json::to_string_pretty(self) {
            Ok(json) => if let Err(e) = std::fs::write(&path, json) { bevy::log::warn!("cannot write {}: {e}", path.display()); },
            Err(e) => bevy::log::warn!("cannot serialise the report: {e}"),
        }
    }
}

/// The report, also when a panic poisoned its lock: the report of a run that panicked is
/// the one most worth reading.
pub(crate) fn lock(report: &Mutex<Report>) -> MutexGuard<'_, Report> {
    report.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
