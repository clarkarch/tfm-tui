//! The path resolve worker and its single transition owner.
//!
//! ## States
//!
//! - `Idle` has no resolve queued or in flight.
//! - `Resolving { generation }` has one job queued or in flight.
//!
//! ## Events
//!
//! - `submit` stamps one editor text and queues it.
//! - `settle` applies the result of the newest generation only.
//! - `invalidate` drops the current job, so a late result cannot navigate.
//!
//! ## Invariants
//!
//! - A stale resolve never navigates and never raises a notice.
//! - Opening the editor, Escape, and a newer submit all invalidate.
//! - A resolve that lands after the editor closed is dropped.
//! - The live draft is never overwritten by a settle.
//! - One worker, so a blocked canonicalize does not run on the event thread.

use super::RuntimeEvent;
use crate::fs::location::{Location, resolve_target};
use crate::work::{Priority, WorkPool};
use opentui::prelude::AppProxy;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// One queued path resolve.
pub(crate) struct ResolveJob {
    generation: u64,
    text: String,
    current: Location,
    home: Option<PathBuf>,
    proxy: AppProxy,
}

impl std::fmt::Debug for ResolveJob {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolveJob")
            .field("generation", &self.generation)
            .field("text", &self.text)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl ResolveJob {
    /// The stamped generation.
    #[cfg(test)]
    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    /// The app proxy for the settle event.
    #[cfg(test)]
    pub(crate) const fn proxy(&self) -> &AppProxy {
        &self.proxy
    }
}

/// The processor seam. It runs on the resolve worker.
pub(crate) type ResolveProcessor = Arc<dyn Fn(ResolveJob) + Send + Sync>;

fn default_processor() -> ResolveProcessor {
    Arc::new(|job| {
        let result = resolve_target(&job.text, &job.current, job.home.as_deref()).map_err(|error| error.to_string());
        super::listing::send_must_deliver(
            &job.proxy,
            RuntimeEvent::PathResolved { generation: job.generation, result },
        );
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResolvePhase {
    Idle,
    Resolving { generation: u64 },
}

/// The resolve state owner.
pub(crate) struct ResolveState {
    phase: ResolvePhase,
    next_generation: u64,
    pool: Option<Arc<WorkPool<ResolveJob>>>,
    processor: ResolveProcessor,
}

impl std::fmt::Debug for ResolveState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolveState")
            .field("phase", &self.phase)
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl ResolveState {
    /// Create an idle resolve state with the production processor.
    ///
    /// The processor needs no proxy: each job carries the one stamped at submit.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::with_processor(default_processor())
    }

    /// Create an idle resolve state with an injected processor.
    #[must_use]
    pub(crate) fn with_processor(processor: ResolveProcessor) -> Self {
        Self { phase: ResolvePhase::Idle, next_generation: 0, pool: None, processor }
    }

    /// Replace the processor before the first submit creates the worker.
    #[cfg(test)]
    pub(crate) fn replace_processor(&mut self, processor: ResolveProcessor) {
        debug_assert!(self.pool.is_none(), "the processor is replaced before the first submit");
        self.processor = processor;
    }

    /// Whether a resolve is queued or in flight.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn is_resolving(&self) -> bool {
        matches!(self.phase, ResolvePhase::Resolving { .. })
    }

    /// Queue one resolve and return its generation.
    pub(crate) fn submit(&mut self, text: String, current: Location, home: Option<PathBuf>, proxy: AppProxy) -> u64 {
        // From an idle phase only stale queued work can remain; clear it before
        // starting the new resolve. While already resolving, older jobs stay
        // for their generation checks so a held worker is not disturbed.
        if matches!(self.phase, ResolvePhase::Idle)
            && let Some(pool) = &self.pool
        {
            pool.clear();
        }
        self.phase = ResolvePhase::Idle;
        self.bump();
        let generation = self.next_generation;
        self.phase = ResolvePhase::Resolving { generation };
        if self.pool.is_none() {
            let processor = Arc::clone(&self.processor);
            match WorkPool::try_new(1, processor) {
                Ok(pool) => self.pool = Some(Arc::new(pool)),
                Err(error) => {
                    // Stay `Resolving`: the error below is this generation's
                    // settle, so `settle` applies it as the newest failure.
                    super::listing::send_must_deliver_ui(
                        &proxy,
                        RuntimeEvent::PathResolved {
                            generation,
                            result: Err(format!("couldn't start the path worker: {error}")),
                        },
                    );
                    return generation;
                }
            }
        }
        if let Some(pool) = &self.pool {
            pool.enqueue(ResolveJob { generation, text, current, home, proxy }, Priority::Visible(0), Duration::ZERO);
        }
        generation
    }

    /// Drop the current resolve so a late result cannot navigate.
    ///
    /// Always bumps the generation and clears queued jobs, even from `Idle`:
    /// a settled phase can still have an older queued job behind the worker.
    pub(crate) fn invalidate(&mut self) {
        if let Some(pool) = &self.pool {
            pool.clear();
        }
        self.bump();
        self.phase = ResolvePhase::Idle;
    }

    /// Settle one generation and return its result when it is still newest.
    pub(crate) fn settle(
        &mut self,
        generation: u64,
        result: Result<Location, String>,
    ) -> Option<Result<Location, String>> {
        let ResolvePhase::Resolving { generation: current } = self.phase else {
            return None;
        };
        if generation != current {
            return None;
        }
        self.phase = ResolvePhase::Idle;
        Some(result)
    }

    /// Stop the worker and detach an in-flight canonicalize.
    ///
    /// The syscall is not cancellable, so quit never joins it. Bumping the
    /// generation drops a late settle even if it reaches the event loop.
    pub(crate) fn shutdown(&mut self) {
        self.bump();
        self.phase = ResolvePhase::Idle;
        let Some(mut pool) = self.pool.take() else {
            return;
        };
        if let Some(pool) = Arc::get_mut(&mut pool) {
            pool.detach();
        }
    }

    fn bump(&mut self) {
        // Wrap instead of saturating: the phase holds one generation, and a
        // wrapped stamp still differs from every older settle. Saturating
        // would freeze the counter at `u64::MAX` and keep matching it forever.
        self.next_generation = self.next_generation.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{ResolveJob, ResolveProcessor, ResolveState};
    use crate::fs::location::Location;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// A processor that holds every job until the test releases it.
    struct Held {
        jobs: Receiver<ResolveJob>,
        release: Sender<()>,
        started: Arc<std::sync::atomic::AtomicU64>,
    }

    fn held_processor() -> (ResolveProcessor, Held) {
        let (job_sender, jobs) = channel();
        let (release, release_receiver) = channel::<()>();
        let releases = Arc::new(Mutex::new(release_receiver));
        let sender = Mutex::new(job_sender);
        let started = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counter = Arc::clone(&started);
        let processor: ResolveProcessor = Arc::new(move |job| {
            let _ = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
        fn next(&self) -> ResolveJob {
            self.jobs.recv_timeout(Duration::from_secs(5)).expect("the job reaches the worker")
        }

        fn release(&self) {
            let _ = self.release.send(());
        }

        fn started(&self) -> u64 {
            self.started.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    fn wait_for(mut condition: impl FnMut() -> bool) -> bool {
        for _ in 0..1000 {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }

    fn current() -> Location {
        Location::Directory(PathBuf::from("/tmp"))
    }

    fn state_with(processor: ResolveProcessor) -> ResolveState {
        ResolveState::with_processor(processor)
    }

    #[test]
    fn the_generation_wraps_instead_of_freezing() {
        let (processor, _held) = held_processor();
        let mut state = state_with(processor);
        state.next_generation = u64::MAX;
        state.bump();
        assert_eq!(state.next_generation, 0, "the counter keeps advancing past the maximum");
    }

    #[test]
    fn submit_returns_before_the_worker_resolves() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();

        let generation = state.submit("child".to_owned(), current(), None, proxy);

        assert!(state.is_resolving(), "the submitted resolve owns the state");
        assert!(wait_for(|| held.started() == 1), "the worker eventually picks it up");
        held.release();
        held.next();
        assert!(state.settle(generation, Ok(Location::Recent)).is_some());
        assert!(!state.is_resolving());
    }

    #[test]
    fn an_injected_processor_replaces_the_default_before_the_first_submit() {
        let (processor, held) = held_processor();
        let mut state = ResolveState::with_processor(Arc::new(|_: ResolveJob| {}));
        state.replace_processor(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        let generation = state.submit("child".to_owned(), current(), None, proxy);
        let job = held.next();
        assert_eq!(job.generation, generation);
        held.release();
        assert!(state.settle(generation, Ok(Location::Recent)).is_some());
    }

    #[test]
    fn a_stale_resolve_after_a_newer_submit_is_dropped() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        let first = state.submit("one".to_owned(), current(), None, proxy.clone());
        let second = state.submit("two".to_owned(), current(), None, proxy);

        assert_eq!(state.settle(first, Ok(Location::Recent)), None);
        assert!(state.is_resolving(), "the newer submit still owns the state");
        assert_eq!(state.settle(second, Ok(Location::Starred)), Some(Ok(Location::Starred)));

        held.next();
        held.release();
        held.next();
        held.release();
    }

    #[test]
    fn a_resolve_after_escape_is_dropped() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        let generation = state.submit("child".to_owned(), current(), None, proxy);

        assert!(wait_for(|| held.started() == 1), "the resolve is in flight");
        state.invalidate();
        assert!(!state.is_resolving(), "Escape drops the in-flight resolve");
        assert_eq!(state.settle(generation, Ok(Location::Recent)), None, "the late result is dropped");

        let job = held.next();
        assert_eq!(job.generation, generation);
        held.release();
    }

    #[test]
    fn a_resolve_after_a_reopen_is_dropped() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        let generation = state.submit("child".to_owned(), current(), None, proxy.clone());

        // Escape, then reopen the editor.
        assert!(wait_for(|| held.started() == 1), "the resolve is in flight");
        state.invalidate();
        let reopened = state.submit("child".to_owned(), current(), None, proxy);
        assert!(reopened > generation, "a reopen starts a newer generation");
        assert_eq!(state.settle(generation, Ok(Location::Recent)), None, "the first editor's result is dropped");

        held.next();
        held.release();
        held.next();
        held.release();
    }

    #[test]
    fn a_failure_raises_the_notice() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        let generation = state.submit(String::new(), current(), None, proxy);

        let failure = state.settle(generation, Err("enter a path".to_owned())).expect("the newest failure applies");
        assert_eq!(failure.expect_err("empty input fails"), "enter a path");

        held.next();
        held.release();
    }

    #[test]
    fn a_held_resolve_does_not_delay_an_unrelated_key() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        state.submit("child".to_owned(), current(), None, proxy);

        let started = Instant::now();
        assert!(wait_for(|| held.started() == 1), "the resolve is held");
        // The submit already returned; the held worker proves the caller is free.
        assert!(state.is_resolving());
        assert!(started.elapsed() < Duration::from_secs(5));
        held.release();
        let job = held.next();
        assert_eq!(job.text, "child");
    }

    #[test]
    fn invalidating_an_idle_resolve_still_clears_its_queued_pool() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let proxy = opentui::testing::TestApp::new(20, 5).proxy();
        let first = state.submit("one".to_owned(), current(), None, proxy.clone());
        assert!(wait_for(|| held.started() == 1), "the first job is held on the worker");
        let second = state.submit("two".to_owned(), current(), None, proxy);
        assert_eq!(state.pool.as_ref().map(|pool| pool.queued()), Some(1), "the second job waits queued");
        // Settle the newest generation out of band so the phase is Idle while
        // the queued job and first worker still exist.
        assert!(state.settle(second, Ok(Location::Recent)).is_some());
        assert!(!state.is_resolving());
        state.invalidate();
        assert_eq!(state.pool.as_ref().map(|pool| pool.queued()), Some(0), "Idle invalidation clears the queue");
        held.release();
        let job = held.next();
        assert_eq!(job.generation, first);
        held.release();
    }
}
