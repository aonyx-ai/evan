//! The times of the statements of each append, for the load test
//!
//! This module exists only on the branch of the load test. Each append that
//! owns its transaction records one [`AppendTimings`] into a global list. The
//! load test takes the list after each run with [`take`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The times of the statements of one append
#[derive(Copy, Clone, Debug, Default)]
pub struct AppendTimings {
    /// The time of `BEGIN`
    pub begin: Duration,

    /// The time of the statement that takes the lock, with the wait
    pub lock: Duration,

    /// The time of the insert
    pub insert: Duration,

    /// The time of the read of the id after an insert that recorded nothing
    pub exists: Duration,

    /// The time of `COMMIT`
    pub commit: Duration,

    /// The time from the return of the lock statement to the return of
    /// `COMMIT`
    pub held: Duration,
}

/// Tells if the statements read the table of tags
///
/// PROTOTYPE for aonyx-ai/evan#102, never merged. The load test sets the
/// value before its first append.
static TAGS_TABLE: AtomicBool = AtomicBool::new(false);

/// Sets if the read of a selection and the check of an append read the table
/// of tags for an item with one tag
pub fn read_tags_table(on: bool) {
    TAGS_TABLE.store(on, Ordering::Relaxed);
}

/// Returns `true` if the statements read the table of tags
pub(crate) fn reads_tags_table() -> bool {
    TAGS_TABLE.load(Ordering::Relaxed)
}

/// The times of each append since the last call of [`take`]
static SAMPLES: Mutex<Vec<AppendTimings>> = Mutex::new(Vec::new());

/// Returns the times of each append since the last call, and clears them
#[must_use]
pub fn take() -> Vec<AppendTimings> {
    let Ok(mut samples) = SAMPLES.lock() else {
        return Vec::new();
    };

    std::mem::take(&mut *samples)
}

/// Adds the times of one append to the list
pub(crate) fn record(timings: AppendTimings) {
    let Ok(mut samples) = SAMPLES.lock() else {
        return;
    };

    samples.push(timings);
}

/// A clock that the steps of one append read
#[derive(Debug)]
pub(crate) struct Laps {
    /// The times so far
    pub(crate) timings: AppendTimings,

    /// The end of the last step
    last: Instant,

    /// The return of the lock statement
    locked: Option<Instant>,
}

impl Laps {
    /// Returns a clock that starts now
    pub(crate) fn start() -> Self {
        Self {
            timings: AppendTimings::default(),
            last: Instant::now(),
            locked: None,
        }
    }

    /// Returns the time since the end of the last step, and starts the next
    pub(crate) fn lap(&mut self) -> Duration {
        let now = Instant::now();
        let elapsed = now - self.last;
        self.last = now;

        elapsed
    }

    /// Marks the return of the lock statement
    pub(crate) fn locked(&mut self) {
        self.timings.lock = self.lap();
        self.locked = Some(self.last);
    }

    /// Marks the return of `COMMIT`, and records the times
    pub(crate) fn committed(mut self) {
        self.timings.commit = self.lap();
        if let Some(locked) = self.locked {
            self.timings.held = self.last - locked;
        }
        record(self.timings);
    }
}
