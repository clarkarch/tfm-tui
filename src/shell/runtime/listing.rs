//! The background listing jobs: one names scan and one window stat pass.
//!
//! ## States
//!
//! - `Idle`: no scan is queued or in flight.
//! - `Scanning { generation }`: the worker reads one location for a generation.
//! - `Stats { generation, paths }`: the worker stats one visible or selected
//!   window for a settled generation.
//!
//! ## Events
//!
//! - `ListingRequested { location, generation }` enqueues one scan and marks any
//!   older scan superseded.
//! - `ListingSettled { generation, outcome }` applies `Loaded` or `Failed`.
//! - `StatsRequested { generation, paths }` enqueues one stat pass over an open
//!   directory.
//! - `StatsSettled { generation, updates }` patches the ready listing by path.
//!
//! ## Invariants
//!
//! - The UI thread only clones a location, enqueues a job, and applies a result.
//! - At most one scan is queued per generation; a newer navigate clears queued
//!   stale jobs and sets the old cancel flag.
//! - A settle applies only when its generation equals the browser generation.
//!   There is no abort: the token settles late work.
//! - A names scan never stats a regular file and leaves `size` and `modified`
//!   unset. Only a symlink's target kind is resolved.
//! - Stats are requested only while `Ready`, for visible or selected paths that
//!   are neither fetched nor failed.
//! - Stats patch by path, not index, so a sort or scroll cannot misapply one.
//! - The listing pool has two workers: a new visible scan must not wait behind
//!   one that cannot be aborted.
//! - The pool lives for the runtime and is built on the first scan.
//! - A cache hit settles synchronously before the placeholder or a job exists,
//!   and only a real scan settle stores one.

use super::RuntimeEvent;
use crate::fs::listing::{
    Entry, ListingError, StatUpdate, scan_names_with_cancel, scan_names_with_stats_cancel, stat_paths,
};
use crate::fs::location::Location;
use crate::fs::virtual_places::{read_recent, read_starred};
use crate::places::PlacesEnvironment;
use crate::work::{Priority, WorkPool};
use opentui::prelude::AppProxy;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A read one worker can perform without the UI thread.
pub trait ListingBackend: Send + Sync + 'static {
    /// Read every entry of one location. The cancel flag is checked between
    /// batches and skips the symlink phase once superseded.
    ///
    /// # Errors
    ///
    /// Return the typed listing error when the location cannot be read.
    fn scan(
        &self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
    ) -> Result<Vec<Entry>, ListingError>;

    /// Read one location with metadata for every entry, for a size or
    /// modified sort. The default reopens the directory; production overrides
    /// this to stat over the same opened handle.
    ///
    /// # Errors
    ///
    /// Return the typed listing error when the location cannot be read.
    fn scan_full(
        &self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
    ) -> Result<Vec<Entry>, ListingError> {
        let mut entries = self.scan(location, places, cancel)?;
        if let Location::Directory(path) = location {
            let names: Vec<OsString> = entries.iter().map(|entry| entry.name.clone()).collect();
            let updates = self.stats(path, &names);
            for update in updates {
                let Some(entry) = entries.iter_mut().find(|entry| entry.path == update.path) else { continue };
                entry.size = update.size;
                entry.modified = update.modified;
            }
        }
        Ok(entries)
    }

    /// Stat one window of names over one opened directory.
    fn stats(&self, dir: &Path, names: &[OsString]) -> Vec<StatUpdate>;
}

/// The production backend over `rustix`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemListingBackend;

impl ListingBackend for SystemListingBackend {
    fn scan(
        &self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
    ) -> Result<Vec<Entry>, ListingError> {
        match location {
            Location::Directory(path) => scan_names_with_cancel(path, cancel),
            Location::Recent => Ok(places.map(|places| read_recent(places.data_home())).unwrap_or_default()),
            Location::Starred => Ok(places.map(|places| read_starred(places.state_home())).unwrap_or_default()),
        }
    }

    fn stats(&self, dir: &Path, names: &[OsString]) -> Vec<StatUpdate> {
        stat_paths(dir, names)
    }

    fn scan_full(
        &self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
    ) -> Result<Vec<Entry>, ListingError> {
        match location {
            Location::Directory(path) => scan_names_with_stats_cancel(path, cancel),
            Location::Recent | Location::Starred => self.scan(location, places, cancel),
        }
    }
}

/// One settle outcome for a scan job.
#[derive(Debug, Clone)]
pub(crate) enum ListingOutcome {
    /// The read produced entries.
    Loaded(Vec<Entry>),
    /// The read failed.
    Failed(ListingError),
}

/// The inputs one listing job can reach without the runtime.
pub(super) struct ListingContext {
    pub(super) proxy: AppProxy,
    pub(super) backend: Arc<dyn ListingBackend>,
}

/// One job handed to a listing worker.
pub(crate) enum ListingJob {
    /// Read a whole location.
    Scan {
        /// The shared sink and backend.
        context: Arc<ListingContext>,
        /// The location to read.
        location: Location,
        /// The stamped listing generation.
        generation: u64,
        /// The per-generation cancel flag.
        cancel: Arc<AtomicBool>,
        /// The injected place environment for Recent and Starred.
        places: Option<PlacesEnvironment>,
        /// Whether every name needs metadata for a size or modified sort.
        full_stats: bool,
    },
    /// Stat one window of names over one directory.
    Stats {
        /// The shared sink and backend.
        context: Arc<ListingContext>,
        /// The directory to open once.
        dir: std::path::PathBuf,
        /// The listing generation the stats belong to.
        generation: u64,
        /// The names in the window.
        names: Vec<OsString>,
        /// Whether this pass covers every name and re-sorts on settle.
        full: bool,
    },
}

/// Run one job on a listing worker.
#[allow(clippy::needless_pass_by_value, reason = "the pool processor contract takes each job by value")]
pub(super) fn process_job(job: ListingJob) {
    match job {
        ListingJob::Scan { context, location, generation, cancel, places, full_stats } => {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let outcome = match if full_stats {
                context.backend.scan_full(&location, places.as_ref(), &cancel)
            } else {
                context.backend.scan(&location, places.as_ref(), &cancel)
            } {
                Ok(entries) => ListingOutcome::Loaded(entries),
                Err(error) => ListingOutcome::Failed(error),
            };
            let _ = context.proxy.send(RuntimeEvent::ListingSettled { generation, outcome, full: full_stats });
        }
        ListingJob::Stats { context, dir, generation, names, full } => {
            let updates = context.backend.stats(&dir, &names);
            let _ = context.proxy.send(RuntimeEvent::StatsSettled { generation, updates, full });
        }
    }
}

/// Build one worker pool for listings.
#[must_use]
pub(super) fn new_pool() -> WorkPool<ListingJob> {
    WorkPool::new(2, Arc::new(process_job))
}

/// The queue priority for one job. A visible window outranks the backlog.
pub(super) const fn priority(visible: bool) -> Priority {
    if visible { Priority::Visible(0) } else { Priority::Backlog }
}

/// Scans run immediately; the runtime owns every delay.
pub(super) const NO_DELAY: Duration = Duration::ZERO;

#[cfg(test)]
mod tests {
    use super::{ListingBackend, ListingContext, ListingJob, new_pool};
    use crate::fs::listing::{Entry, ListingError, StatUpdate};
    use crate::fs::location::Location;
    use crate::places::PlacesEnvironment;
    use crate::work::Priority;
    use opentui::testing::TestApp;
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct ThreadBackend {
        name: Mutex<Option<String>>,
        done: Mutex<Sender<()>>,
    }

    impl ListingBackend for ThreadBackend {
        fn scan(
            &self,
            _location: &Location,
            _places: Option<&PlacesEnvironment>,
            _cancel: &AtomicBool,
        ) -> Result<Vec<Entry>, ListingError> {
            if let Ok(mut name) = self.name.lock() {
                *name = std::thread::current().name().map(str::to_owned);
            }
            if let Ok(done) = self.done.lock() {
                let _ = done.send(());
            }
            Ok(Vec::new())
        }

        fn stats(&self, _dir: &Path, _names: &[OsString]) -> Vec<StatUpdate> {
            Vec::new()
        }
    }

    #[test]
    fn a_scan_runs_on_a_work_thread() {
        let app = TestApp::new(20, 5);
        let (sender, receiver) = channel();
        let backend = Arc::new(ThreadBackend { name: Mutex::new(None), done: Mutex::new(sender) });
        let pool = new_pool();
        pool.enqueue(
            ListingJob::Scan {
                context: Arc::new(ListingContext { proxy: app.proxy(), backend: backend.clone() }),
                location: Location::Directory(Path::new("/tmp").to_path_buf()),
                generation: 1,
                cancel: Arc::new(AtomicBool::new(false)),
                places: None,
                full_stats: false,
            },
            Priority::Visible(0),
            super::NO_DELAY,
        );

        receiver.recv_timeout(Duration::from_secs(5)).expect("the job runs");
        let name = backend.name.lock().expect("the name locks").clone().expect("a thread name");
        assert!(name.starts_with("tfm-work-"), "the scan ran on {name}");
    }
}
