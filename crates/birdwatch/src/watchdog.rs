//! Ends a driven run whose step never finishes.
//!
//! A hung frame cannot be recovered in the process: the step never returns, so neither a
//! test nor the driver regains control. A thread of its own writes the report as it
//! stands and aborts the process, which also ends the other tests in it.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use crate::{lock, report::Report};

/// How often the watchdog checks the running step.
const CHECK_EVERY: Duration = Duration::from_millis(100);

/// The running watchdog of one driver. Dropping it stops the thread.
pub(crate) struct Watchdog {
    state: Arc<State>,
}

struct State {
    started: Instant,
    /// Milliseconds from `started` to the start of the running step, plus one, or 0
    /// between steps.
    busy_since: AtomicU64,
    stop: AtomicBool,
}

impl Watchdog {
    /// Starts watching: a step that runs longer than `limit` writes `report` into `out`
    /// and aborts the process.
    pub(crate) fn start(limit: Duration, report: Arc<Mutex<Report>>, out: PathBuf) -> Self {
        let state = Arc::new(State { started: Instant::now(), busy_since: AtomicU64::new(0), stop: AtomicBool::new(false) });
        let watched = state.clone();
        let spawned = std::thread::Builder::new().name("birdwatch-watchdog".into()).spawn(move || {
            while !watched.stop.load(Ordering::Relaxed) {
                std::thread::sleep(CHECK_EVERY);
                let since = watched.busy_since.load(Ordering::Relaxed);
                if since == 0 { continue; }
                let busy = watched.started.elapsed().saturating_sub(Duration::from_millis(since - 1));
                if busy < limit { continue; }
                let mut report = lock(&report);
                let why = format!("no step finished within {limit:?}");
                report.mark_hung(why.clone());
                report.write(&out);
                eprintln!("birdwatch: {why}. The report is in {}.", out.display());
                std::process::abort();
            }
        });
        if let Err(e) = spawned { bevy::log::warn!("cannot start the watchdog: {e}"); }
        Self { state }
    }

    /// Runs `step` under watch: if it runs longer than the limit, the process ends.
    pub(crate) fn watch<T>(&self, step: impl FnOnce() -> T) -> T {
        let _watched = self.guard();
        step()
    }

    /// Watches from now until the returned guard drops. The guard holds its own handle on
    /// the watchdog's state, so the driver stays free to borrow while it is watched.
    pub(crate) fn guard(&self) -> WatchGuard {
        let ms = self.state.started.elapsed().as_millis() as u64 + 1;
        self.state.busy_since.store(ms, Ordering::Relaxed);
        WatchGuard(self.state.clone())
    }
}

/// Marks the watched step as finished when it drops.
pub(crate) struct WatchGuard(Arc<State>);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.0.busy_since.store(0, Ordering::Relaxed);
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Relaxed);
    }
}
