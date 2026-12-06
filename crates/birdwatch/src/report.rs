//! The report of a driven run, written to `report.json` in the driver's folder.

use std::{path::Path, time::Duration};

use serde::Serialize;

/// What the report holds while the run goes on. Field order is the JSON's order, and the
/// summary comes first because agents read it first.
#[derive(Serialize, Default, Debug)]
pub(crate) struct Report {
    pub(crate) summary: Summary,
    /// Every call made on the driver, in order.
    pub(crate) calls: Vec<Call>,
    /// Every change of a probe's value, in order, starting with each probe's value when
    /// the driver was built.
    pub(crate) probes: Vec<ProbeChange>,
    /// Every step that took three of its frame times or longer, in step order: 50 ms at
    /// 60 frames a second, when a player would see the game hitch.
    pub(crate) stalls: Vec<Stall>,
    /// The wall time of every step in milliseconds, in step order.
    pub(crate) step_ms: Vec<f32>,
    /// Every file the driver wrote, in order, a file written twice listed twice, for
    /// `serve` to answer each request with the files it wrote. The summary's `files`
    /// lists each path once, so it cannot say what one request wrote (#50).
    #[serde(skip)]
    pub(crate) written: Vec<String>,
    /// The call running now, for the watchdog to name.
    #[serde(skip)]
    pub(crate) running: Option<Call>,
}

#[derive(Serialize, Default, Debug)]
pub(crate) struct Summary {
    pub(crate) result: Outcome,
    pub(crate) frames: u64,
    /// The steps' wall times summed up, filled in as the report is written. None before
    /// the first step.
    pub(crate) step_ms: Option<StepStats>,
    /// The last call that failed: it returned an error, or a panic ended it.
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
    /// A call failed, which the test may have expected.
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
    /// What the call's selectors resolved to: each entity, and for pointer actions the
    /// position pointed at, in the order the call resolved them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) resolved: Vec<String>,
    pub(crate) error: Option<String>,
}

/// The spread of the steps' wall times, in milliseconds. Percentiles take the nearest
/// rank, so each is a step time that occurred.
#[derive(Serialize, Clone, Copy, Debug)]
pub(crate) struct StepStats {
    mean: f32,
    median: f32,
    p95: f32,
    p99: f32,
    max: f32,
}

impl StepStats {
    /// The stats of `step_ms`, none when it is empty.
    fn of(step_ms: &[f32]) -> Option<Self> {
        if step_ms.is_empty() { return None; }
        let mut sorted = step_ms.to_vec();
        sorted.sort_by(f32::total_cmp);
        let rank = |p: f32| sorted[((p * sorted.len() as f32).ceil() as usize).clamp(1, sorted.len()) - 1];
        Some(Self { mean: sorted.iter().sum::<f32>() / sorted.len() as f32, median: rank(0.5), p95: rank(0.95), p99: rank(0.99), max: sorted[sorted.len() - 1] })
    }
}

/// A step that took a stall's time or longer.
#[derive(Serialize, Debug)]
pub(crate) struct Stall {
    frame: u64,
    ms: f32,
}

/// A probe's new value and the frame it was read on.
#[derive(Serialize, Debug)]
pub(crate) struct ProbeChange {
    pub(crate) frame: u64,
    pub(crate) probe: String,
    pub(crate) value: String,
}

impl Call {
    /// A call starting now, at `frame`.
    pub(crate) fn new(call: String, frame: u64) -> Self {
        Self { call, frame, resolved: Vec::new(), error: None }
    }
}

impl Report {
    /// Records that the step to `frame` took `ms` of wall time and advanced `frame_time`,
    /// as a stall if it took three of those frame times or longer.
    ///
    /// Each step brings its own frame time, since [`crate::Driver::set_frame_time`] can
    /// change it mid-run. A threshold taken once from the frame time at build missed
    /// every stall of a game slowed from 1 s to 1 ms a frame.
    pub(crate) fn record_step(&mut self, frame: u64, ms: f32, frame_time: Duration) {
        self.step_ms.push(ms);
        self.summary.frames = frame;
        // A zero frame time would make every step a stall. A recording plays such a step
        // for 1 ms, so the threshold uses the same floor.
        let frame_ms = crate::record::step_playback(frame_time).as_secs_f32() * 1000.0;
        if ms >= 3.0 * frame_ms { self.stalls.push(Stall { frame, ms }); }
    }

    /// Records the running call as finished, failed with `error` when it has one.
    pub(crate) fn finish_running(&mut self, error: Option<String>) {
        let Some(mut call) = self.running.take() else { return };
        call.error = error;
        if call.error.is_some() {
            if self.summary.result == Outcome::Ok { self.summary.result = Outcome::Error; }
            self.summary.failed_call = Some(call.clone());
        }
        self.calls.push(call);
    }

    /// Records that `probe` reads `value` from `frame` on.
    pub(crate) fn probe_changed(&mut self, frame: u64, probe: String, value: String) {
        self.probes.push(ProbeChange { frame, probe, value });
    }

    /// Notes what the running call resolved a selector or position to.
    pub(crate) fn resolved(&mut self, what: String) {
        if let Some(call) = self.running.as_mut() { call.resolved.push(what); }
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

    /// Writes the report as `report.json` in `folder`, its step times summed up as they
    /// stand. A report that cannot be written is logged, since the run it describes
    /// already happened.
    pub(crate) fn write(&mut self, folder: &Path) {
        self.summary.step_ms = StepStats::of(&self.step_ms);
        let path = folder.join("report.json");
        match serde_json::to_string_pretty(self) {
            Ok(json) => if let Err(e) = std::fs::write(&path, json) { bevy::log::warn!("cannot write {}: {e}", path.display()); },
            Err(e) => bevy::log::warn!("cannot serialise the report: {e}"),
        }
    }
}
