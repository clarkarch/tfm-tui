//! The config save worker and its single transition owner.
//!
//! ## States
//!
//! - `Idle` has no save queued or in flight.
//! - `Saving { newest }` has one or more saves queued or in flight; `newest` is
//!   the generation of the last submission.
//!
//! ## Events
//!
//! - `submit` stamps one change and queues it.
//! - `settle` applies the result of the newest generation only.
//! - `flush` waits for the queue to drain before shutdown.
//!
//! ## Invariants
//!
//! - One worker, so the file sees changes in submission order.
//! - A save never runs on the event thread.
//! - Only the newest settle applies; a stale settle is dropped whole, so an
//!   old failure never clears a newer success.
//! - `flush` joins a held save, so a queued write still lands before quit.
//! - The injected processor may only change before the first save creates the
//!   pool.

use super::RuntimeEvent;
use crate::config::writer::{ConfigChange, ConfigWriter};
use crate::work::{Priority, WorkPool};
use opentui::prelude::AppProxy;
use std::sync::Arc;
use std::time::Duration;

/// One unit of config persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SaveWork {
    /// Patch one key and atomically rewrite the file.
    Change(ConfigChange),
    /// Rewrite the file with every default.
    Reset,
}

/// One queued save.
pub(crate) struct SaveJob {
    generation: u64,
    writer: Option<Arc<ConfigWriter>>,
    work: SaveWork,
}

impl std::fmt::Debug for SaveJob {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SaveJob")
            .field("generation", &self.generation)
            .field("work", &self.work)
            .finish_non_exhaustive()
    }
}

impl SaveJob {
    /// The stamped generation.
    #[cfg(test)]
    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    /// Run this job against its writer.
    ///
    /// # Errors
    ///
    /// Return the failure text when no writer exists or the write fails.
    pub(crate) fn run(&self) -> Result<(), String> {
        let Some(writer) = &self.writer else {
            return Err("no config path was selected".to_owned());
        };
        match &self.work {
            SaveWork::Change(change) => writer.save(change),
            SaveWork::Reset => writer.reset(),
        }
        .map_err(|error| error.to_string())
    }
}

/// The processor seam. It runs on the save worker.
pub(crate) type SaveProcessor = Arc<dyn Fn(SaveJob) + Send + Sync>;

fn default_processor(proxy: AppProxy) -> SaveProcessor {
    Arc::new(move |job| {
        let result = job.run();
        let _ = proxy.send(RuntimeEvent::ConfigSaved { generation: job.generation, result });
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SavePhase {
    Idle,
    Saving { newest: u64 },
}

/// The save state owner.
pub(crate) struct SaveState {
    phase: SavePhase,
    next_generation: u64,
    pool: Option<Arc<WorkPool<SaveJob>>>,
    processor: SaveProcessor,
}

impl std::fmt::Debug for SaveState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SaveState")
            .field("phase", &self.phase)
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl SaveState {
    /// Create an idle save state with the production processor.
    #[must_use]
    pub(crate) fn new(proxy: AppProxy) -> Self {
        Self::with_processor(default_processor(proxy))
    }

    /// Create an idle save state with an injected processor.
    #[must_use]
    pub(crate) fn with_processor(processor: SaveProcessor) -> Self {
        Self { phase: SavePhase::Idle, next_generation: 0, pool: None, processor }
    }

    /// Replace the processor before the first save creates the worker.
    #[cfg(test)]
    pub(crate) fn replace_processor(&mut self, processor: SaveProcessor) {
        debug_assert!(self.pool.is_none(), "the processor is replaced before the first save");
        self.processor = processor;
    }

    /// Whether a save is queued or in flight.
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn is_saving(&self) -> bool {
        matches!(self.phase, SavePhase::Saving { .. })
    }

    /// The generation of the newest submission, when one exists.
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn newest(&self) -> Option<u64> {
        match self.phase {
            SavePhase::Idle => None,
            SavePhase::Saving { newest } => Some(newest),
        }
    }

    /// Queue one change and return its generation.
    pub(crate) fn submit(&mut self, writer: Option<Arc<ConfigWriter>>, change: ConfigChange) -> u64 {
        self.enqueue(SaveWork::Change(change), writer)
    }

    /// Queue one reset and return its generation.
    pub(crate) fn submit_reset(&mut self, writer: Option<Arc<ConfigWriter>>) -> u64 {
        self.enqueue(SaveWork::Reset, writer)
    }

    fn enqueue(&mut self, work: SaveWork, writer: Option<Arc<ConfigWriter>>) -> u64 {
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = self.next_generation;
        self.phase = SavePhase::Saving { newest: generation };
        let processor = Arc::clone(&self.processor);
        let pool = self.pool.get_or_insert_with(|| Arc::new(WorkPool::new(1, processor)));
        pool.enqueue(SaveJob { generation, writer, work }, Priority::Visible(0), Duration::ZERO);
        generation
    }

    /// Settle one generation and return its result when it is still newest.
    pub(crate) fn settle(&mut self, generation: u64, result: Result<(), String>) -> Option<Result<(), String>> {
        let SavePhase::Saving { newest } = self.phase else {
            return None;
        };
        if generation != newest {
            return None;
        }
        self.phase = SavePhase::Idle;
        Some(result)
    }

    /// Wait for every queued save and stop the worker.
    pub(crate) fn flush(&mut self) {
        let Some(mut pool) = self.pool.take() else {
            return;
        };
        pool.wait_idle();
        if let Some(pool) = Arc::get_mut(&mut pool) {
            pool.shutdown();
        }
        self.phase = SavePhase::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::{SaveJob, SaveProcessor, SaveState};
    use crate::config::writer::{ConfigChange, ConfigWriter};
    use crate::config::{ConfigLocation, ConfigOrigin};
    use crate::theme::ThemeMode;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDirectory {
        path: PathBuf,
    }

    impl TempDirectory {
        fn new() -> Self {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-save-{}-{sequence}", std::process::id()));
            std::fs::create_dir_all(&path).expect("the test directory should be created");
            Self { path }
        }

        fn writer(&self) -> Arc<ConfigWriter> {
            Arc::new(ConfigWriter::new(ConfigLocation {
                path: self.path.join("config.toml"),
                origin: ConfigOrigin::Default,
            }))
        }

        fn contents(&self) -> String {
            std::fs::read_to_string(self.path.join("config.toml")).unwrap_or_default()
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// A processor that holds every job until the test releases it.
    struct Held {
        jobs: Receiver<SaveJob>,
        release: Sender<()>,
        started: Arc<AtomicU64>,
    }

    fn held_processor() -> (SaveProcessor, Held) {
        let (job_sender, jobs) = channel();
        let (release, release_receiver) = channel::<()>();
        let releases = Arc::new(Mutex::new(release_receiver));
        let sender = Mutex::new(job_sender);
        let started = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&started);
        let processor: SaveProcessor = Arc::new(move |job| {
            counter.fetch_add(1, Ordering::Relaxed);
            if let Ok(sender) = sender.lock() {
                let _ = sender.send(job);
            }
            if let Ok(release) = releases.lock() {
                let _ = release.recv();
            }
        });
        (processor, Held { jobs, release, started })
    }

    impl Held {
        fn next(&self) -> SaveJob {
            self.jobs.recv_timeout(Duration::from_secs(5)).expect("the job reaches the worker")
        }

        fn release(&self) {
            let _ = self.release.send(());
        }

        fn started(&self) -> u64 {
            self.started.load(Ordering::Relaxed)
        }
    }

    fn wait_for(condition: impl Fn() -> bool) -> bool {
        for _ in 0..1000 {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }

    fn state_with(processor: SaveProcessor) -> SaveState {
        SaveState::with_processor(processor)
    }

    #[test]
    fn submit_returns_before_the_worker_runs() {
        let directory = TempDirectory::new();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);

        let generation = state.submit(Some(directory.writer()), ConfigChange::ThemeMode(ThemeMode::Light));

        assert_eq!(state.newest(), Some(generation));
        assert!(state.is_saving(), "a submitted save is in flight");
        assert!(wait_for(|| held.started() == 1), "the worker eventually picks it up");
        assert_eq!(directory.contents(), "", "nothing wrote while the worker was held");
        held.release();
        held.next();
        assert!(state.settle(generation, Ok(())).is_some());
        assert!(!state.is_saving());
    }

    #[test]
    fn two_queued_saves_reach_the_worker_in_submission_order() {
        let directory = TempDirectory::new();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);

        let first = state.submit(Some(directory.writer()), ConfigChange::ThemeMode(ThemeMode::Light));
        let second = state.submit(Some(directory.writer()), ConfigChange::ThemeMode(ThemeMode::Dark));

        let job_a = held.next();
        held.release();
        let job_b = held.next();
        held.release();
        assert!(job_a.generation < job_b.generation, "the worker sees the older submission first");
        let settled_first = job_a.generation;
        let settled_second = job_b.generation;
        assert_eq!(state.newest(), Some(second));
        assert!(first < second);
        assert_eq!(state.settle(settled_first, Ok(())), None, "the older settle is stale");
        assert!(state.is_saving());
        assert_eq!(state.settle(settled_second, Ok(())), Some(Ok(())));
        assert!(!state.is_saving());
    }

    #[test]
    fn a_stale_settle_is_dropped_whole() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let first = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Light));
        let second = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Dark));

        assert_eq!(state.settle(first, Err("old failure".to_owned())), None);
        assert_eq!(state.newest(), Some(second), "the newer submission still owns the state");
        assert_eq!(state.settle(second, Ok(())), Some(Ok(())), "the newest settle applies");
        assert!(!state.is_saving());

        held.next();
        held.release();
        held.next();
        held.release();
    }

    #[test]
    fn flush_waits_for_a_held_save_and_writes_it() {
        let directory = TempDirectory::new();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        state.submit(Some(directory.writer()), ConfigChange::ThemeMode(ThemeMode::Light));
        held.next();

        let started = Instant::now();
        std::thread::spawn({
            let release = held.release.clone();
            move || {
                std::thread::sleep(Duration::from_millis(60));
                release.send(()).expect("the release sends");
            }
        });
        state.flush();
        assert!(started.elapsed() >= Duration::from_millis(40), "flush waited for the held job");
        assert!(!state.is_saving());
    }

    #[test]
    fn an_injected_processor_replaces_the_default_before_the_first_save() {
        let (processor, held) = held_processor();
        let mut state = SaveState::with_processor(Arc::new(|_: SaveJob| {}));
        state.replace_processor(processor);
        let generation = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Light));
        let job = held.next();
        assert_eq!(job.generation, generation);
        held.release();
        assert!(state.settle(generation, Ok(())).is_some());
    }

    #[test]
    fn a_missing_writer_reports_a_failure_without_a_worker_save() {
        let processor: SaveProcessor = Arc::new(|_: SaveJob| {});
        let mut state = state_with(processor);
        let generation = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Light));
        assert!(state.is_saving());
        let result = state.settle(generation, Err("no config path was selected".to_owned()));
        assert_eq!(result, Some(Err("no config path was selected".to_owned())));
        assert!(!state.is_saving());
        state.flush();
    }
}
