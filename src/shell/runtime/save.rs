//! The config save worker and its single transition owner.
//!
//! ## States
//!
//! - `Idle` has no save queued or in flight.
//! - `Saving { newest }` has an outstanding job; `newest` is the generation of
//!   the last submission. Entries submitted after the job was enqueued are
//!   pending and uncovered until that job settles or `flush` batches them.
//!
//! ## Events
//!
//! - `submit` stamps one change and appends it in O(1).
//! - `submit_reset` queues a whole-file reset that supersedes pending changes.
//! - `settle` applies the result of one generation and batches any entrant the
//!   job did not cover.
//! - `retry` re-stamps the newest pending entry per writer and schedules.
//! - `flush` batches every uncovered entry before waiting for the queue.
//!
//! ## Invariants
//!
//! - One worker, so the file sees changes in submission order.
//! - A save never runs on the event thread.
//! - A submission only appends while a job is outstanding; the next settle (or
//!   `flush`) batches the remainder, so a burst grows no per-submission work.
//! - At most one queued job exists per writer. A settle or `flush` clears the
//!   queued set and enqueues one job per writer carrying that writer's pending
//!   work. An in-flight job is never cleared; its settle is stale but still
//!   trims the entries it covered.
//! - Every pending entry is covered before `flush` waits, except a failed
//!   entry still waiting for its retry timer.
//! - A submission marks its own entry when a job is outstanding; a settle only
//!   schedules when some pending entry still asks for a job. A failed entry
//!   that no newer submission touched waits for the retry timer.
//! - A job performs one write per writer for its change batch. A reset writes
//!   the defaults as its own first write and applies the changes that followed
//!   it only when the reset succeeded.
//! - Every queued change stays pending until a write that includes it succeeds,
//!   so a failed change is retried by the retry timer instead of being lost.
//! - A failed settle leaves the change pending; when it is the newest settle it
//!   returns to `Idle` so the retry can run.
//! - A job covers its writer's pending entries up to its generation. A job that
//!   was cleared before it ran finds an empty covered set and settles `None`.
//! - `last_error` stays set until a successful write clears every failed
//!   change, or until a reset, so a failure cannot disappear behind a newer
//!   success that did not include it.
//! - Only the newest settle is returned to the runtime; an older settle still
//!   updates the pending set and the sticky error, but never the visible result.
//! - `flush` joins a held save, so a queued write still lands before quit, and
//!   `Drop` runs the same flush when the owner forgot.
//! - The injected processor may only change before the first save creates the
//!   pool.

use super::RuntimeEvent;
use crate::config::writer::{ConfigChange, ConfigWriter};
use crate::work::{Priority, WorkPool};
use opentui::prelude::AppProxy;
use std::collections::BTreeSet;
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

/// One pending change and the writer it belongs to.
#[derive(Clone)]
struct SaveEntry {
    generation: u64,
    writer: Option<Arc<ConfigWriter>>,
    work: SaveWork,
    /// Submitted while a job was outstanding, so a settle must batch it.
    needs_job: bool,
}

/// One queued save. It carries one writer and every pending work for it.
pub(crate) struct SaveJob {
    generation: u64,
    writer: Option<Arc<ConfigWriter>>,
    works: Vec<SaveWork>,
}

impl std::fmt::Debug for SaveJob {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SaveJob")
            .field("generation", &self.generation)
            .field("works", &self.works.len())
            .finish_non_exhaustive()
    }
}

impl SaveJob {
    /// The stamped generation.
    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    /// How many work items this job covers. Test instrumentation.
    #[cfg(test)]
    pub(super) fn works_len(&self) -> usize {
        self.works.len()
    }

    /// Run every work item this job covers for its one writer.
    ///
    /// A reset writes the defaults first; the changes that followed it land in
    /// a second batch only when the reset succeeded. Within a batch the whole
    /// set patches one table, so a failure is reported once and the covered
    /// entries stay pending for the retry.
    ///
    /// # Errors
    ///
    /// Return the first failure text when the writer could not be written.
    pub(crate) fn run(&self) -> Result<(), String> {
        let Some(writer) = &self.writer else {
            return Err("no config path was selected".to_owned());
        };
        let mut first_error: Option<String> = None;
        let mut reset_landed = true;
        if self.works.iter().any(|work| matches!(work, SaveWork::Reset))
            && let Err(error) = writer.reset()
        {
            first_error = Some(error.to_string());
            reset_landed = false;
        }
        let changes: Vec<&ConfigChange> = self
            .works
            .iter()
            .filter_map(|work| match work {
                SaveWork::Change(change) => Some(change),
                SaveWork::Reset => None,
            })
            .collect();
        if reset_landed
            && !changes.is_empty()
            && let Err(error) = writer.save_all(&changes)
            && first_error.is_none()
        {
            first_error = Some(error.to_string());
        }
        first_error.map_or(Ok(()), Err)
    }
}

/// The processor seam. It runs on the save worker.
pub(crate) type SaveProcessor = Arc<dyn Fn(SaveJob) + Send + Sync>;

fn default_processor(proxy: AppProxy) -> SaveProcessor {
    Arc::new(move |job| {
        let result = job.run();
        let _ = proxy.send(RuntimeEvent::ConfigSaved { generation: job.generation(), result });
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SavePhase {
    Idle,
    Saving { newest: u64 },
}

/// How many timer retries one failure streak may arm.
///
/// The error stays visible after the cap; only the automatic retry stops, so a
/// permanently failing path cannot spin forever. A new user change or a
/// successful write starts a fresh streak.
const MAX_RETRY_ROUNDS: u32 = 5;

/// The save state owner.
pub(crate) struct SaveState {
    phase: SavePhase,
    next_generation: u64,
    pending: Vec<SaveEntry>,
    failed: BTreeSet<u64>,
    last_error: Option<String>,
    /// Timer retries armed since the last successful write.
    retry_rounds: u32,
    pool: Option<Arc<WorkPool<SaveJob>>>,
    processor: SaveProcessor,
}

impl std::fmt::Debug for SaveState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SaveState")
            .field("phase", &self.phase)
            .field("pending", &self.pending.len())
            .field("last_error", &self.last_error)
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
        Self {
            phase: SavePhase::Idle,
            next_generation: 0,
            pending: Vec::new(),
            failed: BTreeSet::new(),
            last_error: None,
            retry_rounds: 0,
            pool: None,
            processor,
        }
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

    /// The sticky failure text, until a later write clears it.
    #[must_use]
    pub(crate) fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Queue one change and return its generation.
    #[allow(clippy::needless_pass_by_value, reason = "the owned option keeps every save call site terse")]
    pub(crate) fn submit(&mut self, writer: Option<Arc<ConfigWriter>>, change: ConfigChange) -> u64 {
        // A new user change deserves a fresh retry streak.
        self.retry_rounds = 0;
        let generation = self.next_generation();
        let needs_job = matches!(self.phase, SavePhase::Saving { .. });
        self.pending.push(SaveEntry { generation, writer, work: SaveWork::Change(change), needs_job });
        self.note_submission(generation);
        generation
    }

    /// Queue one reset and return its generation.
    #[allow(clippy::needless_pass_by_value, reason = "the owned option keeps every save call site terse")]
    pub(crate) fn submit_reset(&mut self, writer: Option<Arc<ConfigWriter>>) -> u64 {
        self.pending.clear();
        self.failed.clear();
        self.last_error = None;
        self.retry_rounds = 0;
        let generation = self.next_generation();
        let needs_job = matches!(self.phase, SavePhase::Saving { .. });
        self.pending.push(SaveEntry { generation, writer, work: SaveWork::Reset, needs_job });
        self.note_submission(generation);
        generation
    }

    fn next_generation(&mut self) -> u64 {
        // Wrap instead of saturating: a frozen counter would let a stale
        // settle match forever. A wrapped stamp is still newer than the live
        // phase, and a collision with an ancient pending entry needs 2^64 saves.
        self.next_generation = self.next_generation.wrapping_add(1);
        self.next_generation
    }

    /// Note one stamp without scanning the pending set.
    ///
    /// An idle queue starts a job now. While a job is outstanding the new entry
    /// waits for its settle, which batches every uncovered entry in one job.
    /// This keeps a submission O(1) during a burst.
    fn note_submission(&mut self, generation: u64) {
        match self.phase {
            SavePhase::Idle => self.schedule(),
            SavePhase::Saving { .. } => self.phase = SavePhase::Saving { newest: generation },
        }
    }

    /// Start a job for every pending entry, one job per writer.
    ///
    /// Only called when no job is outstanding or from `flush`, which must cover
    /// the remainder before it waits.
    fn schedule(&mut self) {
        if self.pending.is_empty() {
            self.phase = SavePhase::Idle;
            return;
        }
        let processor = Arc::clone(&self.processor);
        let pool = if let Some(pool) = &self.pool {
            Arc::clone(pool)
        } else {
            let Ok(pool) = WorkPool::try_new(1, processor) else {
                self.phase = SavePhase::Idle;
                self.last_error = Some("couldn't start the save worker".to_owned());
                return;
            };
            let pool = Arc::new(pool);
            self.pool = Some(Arc::clone(&pool));
            pool
        };
        self.enqueue_pending(&pool);
    }

    /// Enqueue the whole pending set on `pool`, one job per writer.
    ///
    /// Each job is stamped with its writer's last pending generation, so the
    /// settle can find the covered prefix and a later submission stays newer.
    fn enqueue_pending(&mut self, pool: &Arc<WorkPool<SaveJob>>) {
        let mut groups: Vec<(Option<Arc<ConfigWriter>>, u64, Vec<SaveWork>)> = Vec::new();
        for entry in &self.pending {
            match groups.iter().position(|(writer, _, _)| same_writer(writer.as_ref(), entry.writer.as_ref())) {
                Some(index) => {
                    if let Some(group) = groups.get_mut(index) {
                        group.1 = entry.generation;
                        group.2.push(entry.work.clone());
                    }
                }
                None => groups.push((entry.writer.clone(), entry.generation, vec![entry.work.clone()])),
            }
        }
        self.phase =
            SavePhase::Saving { newest: groups.iter().map(|(_, generation, _)| *generation).max().unwrap_or(0) };
        for entry in &mut self.pending {
            entry.needs_job = false;
        }
        pool.clear();
        for (writer, generation, works) in groups {
            pool.enqueue(SaveJob { generation, writer, works }, Priority::Visible(0), Duration::ZERO);
        }
    }

    /// The queued job count across writers. Test instrumentation.
    #[cfg(test)]
    pub(super) fn queued(&self) -> usize {
        self.pool.as_ref().map_or(0, |pool| pool.queued())
    }

    /// Whether a timer retry can still make progress.
    ///
    /// A pending entry without a writer can never be written, and an exhausted
    /// failure streak stops arming timers. The error stays visible either way.
    pub(crate) fn retryable(&self) -> bool {
        self.retry_rounds < MAX_RETRY_ROUNDS && self.pending.iter().any(|entry| entry.writer.is_some())
    }

    /// Re-queue every pending change once per writer.
    ///
    /// Each new job covers the writer's older pending entries, so a successful
    /// retry clears them exactly like a normal save. Returns the newest retry
    /// generation, or `None` when nothing is pending, a save is in flight, or
    /// the retry cap is reached.
    pub(crate) fn retry(&mut self) -> Option<u64> {
        if !self.retryable() || matches!(self.phase, SavePhase::Saving { .. }) {
            return None;
        }
        self.retry_rounds = self.retry_rounds.saturating_add(1);
        // One retry per writer, reusing that writer's newest pending entry so a
        // permanently failing path does not grow the pending set every delay.
        let mut positions: Vec<usize> = Vec::new();
        for index in 0..self.pending.len() {
            let writer = self.pending.get(index).and_then(|entry| entry.writer.clone());
            match positions.iter().position(|position| {
                self.pending.get(*position).is_some_and(|entry| same_writer(entry.writer.as_ref(), writer.as_ref()))
            }) {
                Some(slot) => {
                    if let Some(position) = positions.get_mut(slot) {
                        *position = index;
                    }
                }
                None => positions.push(index),
            }
        }
        let mut newest = None;
        for position in positions {
            let generation = self.next_generation();
            if let Some(entry) = self.pending.get_mut(position) {
                entry.generation = generation;
            }
            newest = Some(generation);
        }
        for entry in &mut self.pending {
            entry.needs_job = true;
        }
        self.schedule();
        newest
    }

    /// Settle one generation and return its result when it is still newest.
    pub(crate) fn settle(&mut self, generation: u64, result: Result<(), String>) -> Option<Result<(), String>> {
        let covered = self.covered(generation);
        let newest = matches!(self.phase, SavePhase::Saving { newest } if newest == generation);
        let had_covered = !covered.is_empty();
        if had_covered {
            match &result {
                Ok(()) => {
                    let covered_set: BTreeSet<u64> = covered.into_iter().collect();
                    self.pending.retain(|entry| !covered_set.contains(&entry.generation));
                    for settled in &covered_set {
                        self.failed.remove(settled);
                    }
                    self.failed.retain(|failed| self.pending.iter().any(|entry| entry.generation == *failed));
                    if self.failed.is_empty() {
                        self.last_error = None;
                    }
                    self.retry_rounds = 0;
                }
                Err(error) => {
                    for failed in &covered {
                        self.failed.insert(*failed);
                    }
                    self.last_error = Some(error.clone());
                }
            }
        }
        if newest {
            self.phase = SavePhase::Idle;
        }
        // A newer entry or a reset stays uncovered until a new job carries it.
        // A failed entry that no newer submission touched waits for the retry
        // timer instead of looping on its own failure.
        if self.pending.iter().any(|entry| entry.needs_job) {
            self.schedule();
        }
        if newest && had_covered { Some(result) } else { None }
    }

    /// The pending generations this generation's job covers, oldest first.
    fn covered(&self, generation: u64) -> Vec<u64> {
        let Some(position) = self.pending.iter().position(|entry| entry.generation == generation) else {
            return Vec::new();
        };
        let writer = self.pending.get(position).and_then(|entry| entry.writer.clone());
        self.pending
            .iter()
            .take(position.saturating_add(1))
            .filter(|entry| same_writer(entry.writer.as_ref(), writer.as_ref()))
            .map(|entry| entry.generation)
            .collect()
    }

    /// Wait for every queued save and stop the worker.
    ///
    /// The event loop stops before this runs, so no settle can cover the
    /// entries submitted after the outstanding job. Enqueue one final batch
    /// for exactly those uncovered entries before waiting.
    ///
    /// This never starts a pool. `Drop` runs it a second time after
    /// [`ShellRuntime`](super::ShellRuntime) already flushed, and a second
    /// start would re-run the failed entries that are waiting for a retry.
    pub(crate) fn flush(&mut self) {
        let Some(mut pool) = self.pool.take() else {
            self.phase = SavePhase::Idle;
            return;
        };
        self.enqueue_uncovered(&pool);
        pool.wait_idle();
        if let Some(pool) = Arc::get_mut(&mut pool) {
            pool.shutdown();
        }
        self.phase = SavePhase::Idle;
    }

    /// Enqueue only the entries no outstanding job covers, without clearing
    /// the queue.
    ///
    /// [`enqueue_pending`](Self::enqueue_pending) re-batches the whole pending
    /// set and clears queued jobs first, which duplicates the work of an
    /// in-flight job. A flush cannot settle the in-flight job, so it must add
    /// one job for the later entries and leave the rest alone.
    fn enqueue_uncovered(&mut self, pool: &Arc<WorkPool<SaveJob>>) {
        let mut groups: Vec<(Option<Arc<ConfigWriter>>, u64, Vec<SaveWork>)> = Vec::new();
        for entry in self.pending.iter().filter(|entry| entry.needs_job) {
            match groups.iter().position(|(writer, _, _)| same_writer(writer.as_ref(), entry.writer.as_ref())) {
                Some(index) => {
                    if let Some(group) = groups.get_mut(index) {
                        group.1 = entry.generation;
                        group.2.push(entry.work.clone());
                    }
                }
                None => groups.push((entry.writer.clone(), entry.generation, vec![entry.work.clone()])),
            }
        }
        if groups.is_empty() {
            return;
        }
        self.phase =
            SavePhase::Saving { newest: groups.iter().map(|(_, generation, _)| *generation).max().unwrap_or(0) };
        for entry in &mut self.pending {
            entry.needs_job = false;
        }
        for (writer, generation, works) in groups {
            pool.enqueue(SaveJob { generation, writer, works }, Priority::Visible(0), Duration::ZERO);
        }
    }
}

impl Drop for SaveState {
    fn drop(&mut self) {
        self.flush();
    }
}

fn same_writer(left: Option<&Arc<ConfigWriter>>, right: Option<&Arc<ConfigWriter>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

#[cfg(test)]
pub(super) mod tests {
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
    pub(super) struct Held {
        jobs: Receiver<SaveJob>,
        release: Sender<()>,
        started: Arc<AtomicU64>,
    }

    pub(super) fn held_processor() -> (SaveProcessor, Held) {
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
        pub(super) fn next(&self) -> SaveJob {
            self.jobs.recv_timeout(Duration::from_secs(5)).expect("the job reaches the worker")
        }

        pub(super) fn release(&self) {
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
        assert!(state.settle(generation, Ok(())).is_some());
        assert!(!state.is_saving());
    }

    #[test]
    fn a_change_submitted_during_a_job_is_batched_after_it() {
        let directory = TempDirectory::new();
        let writer = directory.writer();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);

        let first = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        held.next();
        let second = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Dark));
        assert_eq!(state.queued(), 0, "the submission waits for the in-flight settle");

        held.release();
        assert_eq!(state.settle(first, Ok(())), None, "the older settle is stale");
        let job_b = held.next();
        held.release();
        assert!(first < second);
        assert_eq!(job_b.generation, second, "the batch is stamped by the uncovered submission");
        assert_eq!(job_b.works_len(), 1, "only the uncovered change is batched");
        assert_eq!(state.newest(), Some(job_b.generation));
        assert!(state.is_saving());
        assert_eq!(state.settle(job_b.generation, Ok(())), Some(Ok(())));
        assert!(!state.is_saving());
        assert!(state.pending.is_empty());
    }

    #[test]
    fn a_reset_and_a_following_change_write_in_two_batches() {
        let directory = TempDirectory::new();
        let writer = directory.writer();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);

        let reset = state.submit_reset(Some(Arc::clone(&writer)));
        let reset_job = held.next();
        let change = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        held.release();
        reset_job.run().expect("the reset writes");
        assert_eq!(state.settle(reset, Ok(())), None, "the reset settle is stale");
        let job = held.next();
        held.release();

        assert_eq!(job.works_len(), 1, "the change waits for the reset outcome");
        job.run().expect("the change writes");
        assert_eq!(writer.writes(), 2, "a reset is its own first write");
        let saved = directory.contents();
        assert!(saved.contains("mode = \"light\""), "the following change still lands: {saved}");
        assert!(saved.contains("[appearance]"), "the reset wrote the defaults first");
        assert_eq!(state.settle(job.generation, Ok(())), Some(Ok(())));
        assert_eq!(change, job.generation, "the batch covers the change");
        assert!(state.pending.is_empty());
    }

    #[test]
    fn a_failed_reset_keeps_the_following_change_pending() {
        let directory = TempDirectory::new();
        let path = directory.path.join("config.toml");
        std::fs::create_dir(&path).expect("the holding directory");
        let writer = directory.writer();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);

        let reset = state.submit_reset(Some(Arc::clone(&writer)));
        let reset_job = held.next();
        state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        held.release();
        let result = reset_job.run();
        assert!(result.is_err(), "the reset fails against a directory");
        assert_eq!(state.settle(reset, result), None, "the reset settle is stale");

        let job = held.next();
        held.release();
        assert_eq!(job.works_len(), 2, "the retry batch keeps the reset ahead of the change");
        let error = job.run().err().unwrap_or_default();
        assert_eq!(writer.writes(), 2, "both attempts fail at the reset");
        assert!(state.settle(job.generation, Err(error)).is_some_and(|result| result.is_err()));
        assert_eq!(state.pending.len(), 2, "both the reset and the change stay pending");
    }

    #[test]
    fn a_burst_keeps_one_queued_job_and_writes_once() {
        let directory = TempDirectory::new();
        let writer = directory.writer();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);

        let first = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        held.next();
        for _ in 0..50 {
            state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Dark));
            assert_eq!(state.queued(), 0, "a submission only appends while the job is in flight");
        }
        assert_eq!(state.pending.len(), 51, "every submission stays pending until a write covers it");
        held.release();
        assert_eq!(state.settle(first, Ok(())), None, "the first settle is stale");
        let job = held.next();
        held.release();
        assert_eq!(job.generation, state.newest().expect("a save is still outstanding"));
        assert_eq!(job.works_len(), 50, "the single queued job covers the whole uncovered burst");
        assert_eq!(writer.writes(), 0, "only the worker writes");
        job.run().expect("the batch writes once");

        assert_eq!(writer.writes(), 1, "one job is one write for its writer");
        assert_eq!(state.settle(job.generation, Ok(())), Some(Ok(())));
        assert!(state.pending.is_empty(), "the success covers the whole burst");
        assert!(!state.is_saving());
        let saved = directory.contents();
        assert!(saved.contains("mode = \"dark\""), "the last value wins: {saved}");

        let cleared = state.settle(first, Ok(()));
        assert_eq!(cleared, None, "the cleared first job settles empty");
    }

    #[test]
    #[allow(clippy::print_stderr, reason = "the stress timing is diagnostic output")]
    fn stress_burst_submissions() {
        let directory = TempDirectory::new();
        let writer = directory.writer();
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let first = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        held.next();
        let started = Instant::now();
        for _ in 0..10_000 {
            state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Dark));
        }
        eprintln!("10k submits took {:?}", started.elapsed());
        assert_eq!(state.queued(), 0, "the burst never queues per submission");
        held.release();
        assert_eq!(state.settle(first, Ok(())), None);
        let job = held.next();
        held.release();
        assert_eq!(job.works_len(), 10_000, "one batch carries the whole burst");
    }

    #[test]
    fn a_stale_settle_is_dropped_whole() {
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let first = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Light));
        held.next();
        let second = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Dark));

        assert_eq!(state.settle(first, Err("old failure".to_owned())), None);
        held.release();
        let queued = held.next();
        held.release();
        assert_eq!(queued.generation, second, "the queued job covers both submissions");
        assert_eq!(queued.works_len(), 2, "a failed first entry stays in the batch");
        assert_eq!(state.newest(), Some(second), "the newer submission still owns the state");
        assert_eq!(state.settle(second, Ok(())), Some(Ok(())), "the newest settle applies");
        assert!(!state.is_saving());
        assert!(state.pending.is_empty());
        assert_eq!(state.last_error(), None, "the batch success clears the stale failure");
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
                std::thread::sleep(Duration::from_millis(10));
                release.send(()).expect("the flush batch releases");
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
    fn the_save_generation_wraps_instead_of_freezing() {
        let processor: SaveProcessor = Arc::new(|_: SaveJob| {});
        let mut state = state_with(processor);
        state.next_generation = u64::MAX;
        assert_eq!(state.next_generation(), 0, "the counter keeps advancing past the maximum");
    }

    #[test]
    fn a_writerless_failure_never_arms_a_retry() {
        let processor: SaveProcessor = Arc::new(|_: SaveJob| {});
        let mut state = state_with(processor);
        let generation = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Light));
        assert!(!state.retryable(), "nothing can be written without a writer");
        assert_eq!(state.retry(), None);

        let _ = state.settle(generation, Err("no config path was selected".to_owned()));
        assert!(!state.retryable(), "the failed writerless entry still cannot retry");
        assert_eq!(state.retry(), None);
        assert!(state.last_error().is_some(), "the error stays visible");
        state.flush();
    }

    #[test]
    fn a_permanent_failure_stops_after_the_retry_cap() {
        let directory = TempDirectory::new();
        let path = directory.path.join("config.toml");
        std::fs::create_dir(&path).expect("the holding directory");
        let (processor, held) = held_processor();
        let mut state = state_with(processor);
        let first = state.submit(Some(directory.writer()), ConfigChange::ThemeMode(ThemeMode::Light));
        let job = held.next();
        held.release();
        assert!(state.settle(first, job.run()).is_some_and(|result| result.is_err()));

        let mut rounds = 0;
        while let Some(generation) = state.retry() {
            rounds += 1;
            let job = held.next();
            held.release();
            assert!(state.settle(generation, job.run()).is_some_and(|result| result.is_err()));
        }
        assert_eq!(rounds, super::MAX_RETRY_ROUNDS, "the cap bounds the retry loop");
        assert!(state.last_error().is_some(), "the exhausted error stays visible");
        state.flush();
    }

    #[test]
    fn flush_batches_only_uncovered_entries_and_drop_does_not_repeat_it() {
        let recorded: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&recorded);
        let processor: SaveProcessor = Arc::new(move |job: SaveJob| {
            if let Ok(mut recorded) = sink.lock() {
                recorded.push(job.works_len());
            }
        });
        let mut state = state_with(processor);
        let _first = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Light));
        let _second = state.submit(None, ConfigChange::ThemeMode(ThemeMode::Dark));
        state.flush();
        assert_eq!(*recorded.lock().expect("recorded"), vec![1, 1], "the final batch skips the covered entry");

        let seen = Arc::clone(&recorded);
        drop(state);
        assert_eq!(*seen.lock().expect("recorded"), vec![1, 1], "drop does not flush a second batch");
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

#[cfg(test)]
mod review_tests {
    use super::{ConfigChange, ConfigWriter, SaveState};
    use crate::config::{ConfigLocation, ConfigOrigin};
    use crate::theme::ThemeMode;
    use std::sync::Arc;

    #[test]
    fn an_older_failed_save_is_not_reported_or_written() {
        let root = std::env::temp_dir().join(format!("tfm-save-swallow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let bad = root.join("bad");
        std::fs::create_dir_all(&bad).expect("bad directory");
        let good = root.join("config.toml");

        let (processor, held) = super::tests::held_processor();
        let mut state = SaveState::with_processor(processor);
        let bad_writer = Arc::new(ConfigWriter::new(ConfigLocation { path: bad, origin: ConfigOrigin::Default }));
        let good_writer =
            Arc::new(ConfigWriter::new(ConfigLocation { path: good.clone(), origin: ConfigOrigin::Default }));

        let first = state.submit(Some(bad_writer), ConfigChange::ThemeMode(ThemeMode::Light));
        let job_a = held.next();
        let second = state.submit(
            Some(good_writer),
            ConfigChange::ThemeName(crate::theme::ThemeName::parse("github").expect("name")),
        );

        held.release();
        let first_result = job_a.run();
        assert!(first_result.is_err());
        assert_eq!(state.settle(first, first_result), None, "the older failure is swallowed");
        let duplicate = held.next();
        held.release();
        let duplicate_generation = duplicate.generation;
        let duplicate_result = duplicate.run();
        assert!(duplicate_result.is_err(), "the bad writer job is re-queued for the same entries");
        assert_eq!(state.settle(duplicate_generation, duplicate_result), None, "the same generation settles twice");
        let job_b = held.next();
        held.release();
        job_b.run().expect("the second save writes");
        assert_eq!(state.settle(second, Ok(())), Some(Ok(())));

        let saved = std::fs::read_to_string(&good).expect("config");
        assert!(saved.contains("github"), "only the second change is on disk");
        assert!(!saved.contains("mode"), "the failed first change is absent: {saved}");

        // The still-pending bad entry waits for the retry timer now.
        let retry_generation = state.retry().expect("the failed writer retries");
        assert!(retry_generation > second);
        let retry = held.next();
        held.release();
        assert!(retry.run().is_err(), "the bad writer still fails");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_change_stays_pending_and_is_retried_by_the_next_save() {
        let root = std::env::temp_dir().join(format!("tfm-save-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let path = root.join("config.toml");
        // A directory at the file path makes the first write fail.
        std::fs::create_dir(&path).expect("holding directory");
        let writer = Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default }));

        let (processor, held) = super::tests::held_processor();
        let mut state = SaveState::with_processor(processor);
        let first = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        let job_a = held.next();
        let second = state.submit(
            Some(Arc::clone(&writer)),
            ConfigChange::ThemeName(crate::theme::ThemeName::parse("github").expect("name")),
        );

        held.release();
        let first_result = job_a.run();
        assert!(first_result.is_err(), "the first change fails while the path is a directory");
        assert_eq!(state.settle(first, first_result), None, "the older failure is not the visible result");
        assert!(state.last_error().is_some(), "the failure stays sticky");

        std::fs::remove_dir(&path).expect("clear the holding directory");
        let job_b = held.next();
        held.release();
        job_b.run().expect("the next save retries the failed change and writes both");
        assert_eq!(state.settle(second, Ok(())), Some(Ok(())));
        assert_eq!(state.last_error(), None, "the successful retry clears the sticky error");

        let saved = std::fs::read_to_string(&path).expect("config");
        assert!(saved.contains("mode = \"light\""), "the failed change was retried: {saved}");
        assert!(saved.contains("github"), "the newer change also landed: {saved}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn retry_reissues_the_failed_change_once() {
        let root = std::env::temp_dir().join(format!("tfm-save-retry-job-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let path = root.join("config.toml");
        std::fs::create_dir(&path).expect("holding directory");
        let writer = Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default }));

        let (processor, held) = super::tests::held_processor();
        let mut state = SaveState::with_processor(processor);
        let first = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        let job = held.next();
        held.release();
        assert!(matches!(state.settle(first, job.run()), Some(Err(_))), "the first write fails");

        let retry = state.retry().expect("the failed change retries");
        assert!(retry > first);
        assert!(state.retry().is_none(), "one retry is in flight at a time");
        std::fs::remove_dir(&path).expect("clear the holding directory");
        let retry_job = held.next();
        held.release();
        retry_job.run().expect("the retry writes the pending change");
        assert_eq!(state.settle(retry, Ok(())), Some(Ok(())));
        assert_eq!(state.last_error(), None);

        let saved = std::fs::read_to_string(&path).expect("config");
        assert!(saved.contains("mode = \"light\""), "the retry covered the change: {saved}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repeated_retries_do_not_grow_the_pending_set() {
        let root = std::env::temp_dir().join(format!("tfm-save-retry-growth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let path = root.join("config.toml");
        std::fs::create_dir(&path).expect("holding directory");
        let writer = Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default }));
        let (processor, held) = super::tests::held_processor();
        let mut state = SaveState::with_processor(processor);
        let first = state.submit(Some(Arc::clone(&writer)), ConfigChange::ThemeMode(ThemeMode::Light));
        let job = held.next();
        held.release();
        assert!(state.settle(first, job.run()).is_some_and(|result| result.is_err()));

        for _ in 0..3 {
            let retry = state.retry().expect("the failed change retries");
            assert_eq!(state.pending.len(), 1, "the retry reuses the pending entry");
            let retry_job = held.next();
            held.release();
            assert!(state.settle(retry, retry_job.run()).is_some_and(|result| result.is_err()));
        }
        state.flush();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_drop_flushes_a_queued_save() {
        let root = std::env::temp_dir().join(format!("tfm-save-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let path = root.join("config.toml");
        let writer = Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default }));
        {
            let mut state =
                SaveState::with_processor(super::default_processor(opentui::testing::TestApp::new(1, 1).proxy()));
            state.submit(Some(writer), ConfigChange::ThemeMode(ThemeMode::Light));
        }
        let saved = std::fs::read_to_string(&path).expect("the drop flushed the write");
        assert!(saved.contains("mode = \"light\""), "{saved}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
