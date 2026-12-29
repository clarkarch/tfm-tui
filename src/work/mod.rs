//! A bounded worker pool with priority ordering.
//!
//! ## States
//!
//! - `Idle` has an empty queue and no runnable work.
//! - `Running` has queued work or a worker in flight.
//! - `Stopped` refuses new work and lets the workers exit.
//!
//! ## Events
//!
//! - `enqueue` pushes one job and wakes one worker.
//! - `clear` drops queued jobs but keeps the workers alive.
//! - `wait_idle` blocks until no job is queued or in flight.
//! - `shutdown` stops the queue, wakes all workers, and joins them.
//! - `detach` stops the queue and wakes all workers without joining them.
//! - `spawn_detached` starts one named one-shot thread and reports a failed
//!   spawn.
//!
//! ## Invariants
//!
//! - A `Visible` job outranks every `Backlog` job.
//! - Ready jobs outrank delayed jobs; among delayed jobs the earliest
//!   `not_before` is served first, whatever its priority, so the worker never
//!   sleeps past an earlier deadline. A delayed job's `not_before` is absolute.
//! - Jobs of the same rank keep their enqueue order.
//! - A stopped pool refuses work.
//! - A failed worker spawn is reported by `try_new`; `new` is the lossy
//!   compatibility path that yields a stopped pool instead of a silent empty
//!   one that would accept jobs it can never run.
//! - A worker that finds only delayed jobs sleeps until the earliest one is due,
//!   without popping it, so a newly enqueued ready job still wins.
//! - A worker that pops a job is counted in flight until the processor returns,
//!   even when the processor panics.
//! - The phase returns to `Idle` only when no job is queued and none is in
//!   flight.
//! - The pool is shared behind an `Arc`, so `enqueue` takes `&self` and the
//!   sequence number is a relaxed atomic.
//! - The pool knows nothing about the job type; the processor closure owns the
//!   domain work and any sink it needs.
//! - A detached pool drops its queued jobs; each worker still finishes the job
//!   it holds and then exits. Detaching never waits for that job.
//! - A one-shot detached worker owns its closure and is never queued or joined;
//!   a failed spawn is returned to the caller instead of silently dropping the
//!   job.

pub mod cpu;
pub mod gate;

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How soon a job should run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Behind every visible index.
    Backlog,
    /// One visible index; lower indices run first.
    Visible(u32),
}

impl Priority {
    fn rank(self) -> (u8, u32) {
        match self {
            Self::Backlog => (0, u32::MAX),
            Self::Visible(index) => (1, u32::MAX.saturating_sub(index)),
        }
    }
}

/// The public phase view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseView {
    /// No runnable work.
    Idle,
    /// Work is queued or in flight.
    Running,
    /// The pool will not accept work.
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Running,
    Stopped,
}

struct Queued<J> {
    seq: u64,
    job: J,
    priority: Priority,
    not_before: Instant,
    /// Whether the job is ready to run. Promotion from delayed to ready is an
    /// explicit worker transition, so `Ord` never reads the wall clock.
    ready: bool,
}

impl<J> Queued<J> {
    fn is_ready(&self) -> bool {
        self.ready
    }
}

impl<J> PartialEq for Queued<J> {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq
    }
}

impl<J> Eq for Queued<J> {}

impl<J> PartialOrd for Queued<J> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<J> Ord for Queued<J> {
    fn cmp(&self, other: &Self) -> Ordering {
        // Pure comparison over stored fields: no clock read, so the heap sees
        // one total order for the whole duration of a comparison.
        match (self.ready, other.ready) {
            // A ready job always outranks a delayed one, so a worker never
            // sleeps past work it could run now.
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            // Among delayed jobs the earliest deadline wins, whatever their
            // priority: the worker sleeps until the top one is due, so a
            // later high-priority job must not hide an earlier low one.
            (false, false) => other
                .not_before
                .cmp(&self.not_before)
                .then_with(|| self.priority.rank().cmp(&other.priority.rank()))
                .then_with(|| other.seq.cmp(&self.seq)),
            (true, true) => self
                .priority
                .rank()
                .cmp(&other.priority.rank())
                .then_with(|| other.not_before.cmp(&self.not_before))
                .then_with(|| other.seq.cmp(&self.seq)),
        }
    }
}

struct Queue<J> {
    jobs: BinaryHeap<Queued<J>>,
    /// Workers that popped a job and have not settled it.
    working: usize,
    phase: Phase,
    /// A detached pool that still drains its queued jobs before its workers
    /// exit, used by the child reaper so queued children are never dropped
    /// unreaped.
    drain_on_stop: bool,
}

struct Shared<J> {
    queue: Mutex<Queue<J>>,
    wake: Condvar,
}

/// Why a worker pool could not start.
#[derive(Debug)]
pub struct SpawnError {
    source: std::io::Error,
}

impl SpawnError {
    /// The underlying OS spawn failure.
    #[must_use]
    pub const fn io_error(&self) -> &std::io::Error {
        &self.source
    }
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "couldn't start a worker thread: {}", self.source)
    }
}

impl std::error::Error for SpawnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Spawn one detached worker thread for a single job.
///
/// The thread runs `job` once and exits; dropping its join handle detaches it.
/// No queue or pool is created.
///
/// # Errors
///
/// Returns the OS spawn failure when the thread cannot start; the caller still
/// owns the job's inputs and decides how to deliver them.
pub fn spawn_detached(name: impl Into<String>, job: impl FnOnce() + Send + 'static) -> Result<(), SpawnError> {
    let named = name.into();
    std::thread::Builder::new().name(named).spawn(job).map(drop).map_err(|source| SpawnError { source })
}

/// A fixed set of workers draining a priority queue.
pub struct WorkPool<J: Send + 'static> {
    shared: Arc<Shared<J>>,
    handles: Vec<std::thread::JoinHandle<()>>,
    next_seq: AtomicU64,
}

impl<J: Send + 'static> std::fmt::Debug for WorkPool<J> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("WorkPool").field("workers", &self.handles.len()).finish_non_exhaustive()
    }
}

impl<J: Send + 'static> WorkPool<J> {
    /// Spawn a pool with `workers` threads running `processor`.
    ///
    /// A spawn failure yields a stopped pool that refuses work. Callers that
    /// can report the failure use [`Self::try_new`] instead.
    #[must_use]
    #[allow(
        clippy::needless_pass_by_value,
        reason = "the pool takes ownership of the processor and hands clones to its workers"
    )]
    pub fn new(workers: usize, processor: Arc<dyn Fn(J) + Send + Sync>) -> Self {
        Self::try_new(workers, processor).unwrap_or_else(|_| Self::stopped())
    }

    /// Spawn a pool with `workers` threads, reporting a failed spawn.
    ///
    /// Every worker started before the failure is stopped and joined, so a
    /// partial pool never escapes.
    ///
    /// # Errors
    ///
    /// Returns the OS spawn failure when a worker thread cannot start.
    #[allow(clippy::needless_pass_by_value, reason = "the pool keeps the processor alive for its workers")]
    pub fn try_new(workers: usize, processor: Arc<dyn Fn(J) + Send + Sync>) -> Result<Self, SpawnError> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue { jobs: BinaryHeap::new(), working: 0, phase: Phase::Idle, drain_on_stop: false }),
            wake: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(workers.max(1));
        for index in 0..workers.max(1) {
            let worker_shared = Arc::clone(&shared);
            let worker_processor = Arc::clone(&processor);
            match std::thread::Builder::new()
                .name(format!("tfm-work-{index}"))
                .spawn(move || work(&worker_shared, &worker_processor))
            {
                Ok(handle) => handles.push(handle),
                Err(source) => {
                    if let Ok(mut queue) = shared.queue.lock() {
                        queue.phase = Phase::Stopped;
                    }
                    shared.wake.notify_all();
                    for handle in handles.drain(..) {
                        let _ = handle.join();
                    }
                    return Err(SpawnError { source });
                }
            }
        }
        Ok(Self { shared, handles, next_seq: AtomicU64::new(0) })
    }

    /// A pool with no workers that refuses every job.
    fn stopped() -> Self {
        Self {
            shared: Arc::new(Shared {
                queue: Mutex::new(Queue {
                    jobs: BinaryHeap::new(),
                    working: 0,
                    phase: Phase::Stopped,
                    drain_on_stop: false,
                }),
                wake: Condvar::new(),
            }),
            handles: Vec::new(),
            next_seq: AtomicU64::new(0),
        }
    }

    /// The running phase.
    #[must_use]
    pub fn phase(&self) -> PhaseView {
        // A poisoned queue still holds a readable phase; reporting it as idle
        // would hide a stopped or busy pool.
        let queue = self.shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
        match queue.phase {
            Phase::Running => PhaseView::Running,
            Phase::Stopped => PhaseView::Stopped,
            Phase::Idle => PhaseView::Idle,
        }
    }

    /// The queued job count, excluding jobs in flight.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().unwrap_or_else(PoisonError::into_inner).jobs.len()
    }

    /// Push one job, to run after `delay`.
    ///
    /// A stopped pool refuses the job.
    pub fn enqueue(&self, job: J, priority: Priority, delay: Duration) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        if queue.phase == Phase::Stopped {
            return;
        }
        let seq = self.next_seq.fetch_add(1, AtomicOrdering::Relaxed);
        // An absurd delay must not panic the enqueuer; it saturates to now.
        let now = Instant::now();
        let not_before = now.checked_add(delay).unwrap_or(now);
        queue.jobs.push(Queued { seq, job, priority, not_before, ready: delay.is_zero() });
        queue.phase = Phase::Running;
        drop(queue);
        self.shared.wake.notify_one();
    }

    /// Drop every queued job. In-flight jobs still settle.
    pub fn clear(&self) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        queue.jobs.clear();
        if queue.working == 0 && queue.phase == Phase::Running {
            queue.phase = Phase::Idle;
        }
        drop(queue);
        self.shared.wake.notify_all();
    }

    /// Wait until no job is queued and none is in flight.
    ///
    /// A stopped pool also returns at once.
    pub fn wait_idle(&self) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        while queue.phase != Phase::Stopped && (queue.working != 0 || !queue.jobs.is_empty()) {
            match self.shared.wake.wait(queue) {
                Ok(next) => queue = next,
                Err(poisoned) => queue = poisoned.into_inner(),
            }
        }
    }

    /// Stop the queue and wake every worker, without joining them.
    ///
    /// Use this when a worker may be blocked in work that cannot be cancelled,
    /// such as waiting out a long-lived child process, and the caller must not
    /// hold the process exit. Queued jobs are dropped, and each worker exits
    /// after the job it already holds returns. The dropped handles detach the
    /// threads, so no later drop of this pool can join them either.
    pub fn detach(&mut self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.phase = Phase::Stopped;
            queue.drain_on_stop = false;
            queue.jobs.clear();
        }
        self.shared.wake.notify_all();
        // Dropping a JoinHandle detaches its thread instead of joining it.
        self.handles.clear();
    }

    /// Stop accepting work without joining, but let each worker finish the
    /// queued jobs in front of it before exiting. A queued job that owns a
    /// resource needing cleanup, such as a child process, is therefore never
    /// dropped unreaped.
    pub fn detach_draining(&mut self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.phase = Phase::Stopped;
            queue.drain_on_stop = true;
        }
        self.shared.wake.notify_all();
        self.handles.clear();
    }

    /// Stop the queue, wake every worker, and join them.
    pub fn shutdown(&mut self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.phase = Phase::Stopped;
            queue.jobs.clear();
        }
        self.shared.wake.notify_all();
        let current = std::thread::current().id();
        for handle in self.handles.drain(..) {
            // A job may drop the last `Arc` to its own pool, so shutdown can run
            // on a worker thread. Joining that handle would join the current
            // thread; detaching it lets the worker return after this call.
            if handle.thread().id() == current {
                continue;
            }
            let _ = handle.join();
        }
    }
}

impl<J: Send + 'static> Drop for WorkPool<J> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn work<J: Send + 'static>(shared: &Arc<Shared<J>>, processor: &Arc<dyn Fn(J) + Send + Sync>) {
    loop {
        let job = {
            let Ok(mut queue) = shared.queue.lock() else {
                return;
            };
            loop {
                let now = Instant::now();
                if queue.phase == Phase::Stopped && !queue.drain_on_stop {
                    return;
                }
                if let Some(top) = queue.jobs.peek() {
                    if top.is_ready() {
                        let Some(queued) = queue.jobs.pop() else {
                            continue;
                        };
                        queue.working = queue.working.saturating_add(1);
                        break queued.job;
                    }
                    if top.not_before <= now {
                        // Promote the earliest due delayed job to ready with
                        // an explicit state change, keeping `Ord` pure.
                        let Some(mut due) = queue.jobs.pop() else {
                            continue;
                        };
                        due.ready = true;
                        queue.jobs.push(due);
                        continue;
                    }
                    if queue.phase == Phase::Stopped {
                        return;
                    }
                    // Keep the delayed job queued and sleep until the earliest
                    // one is due, so a ready job enqueued meanwhile still wins.
                    let wait = top.not_before.saturating_duration_since(now);
                    match shared.wake.wait_timeout(queue, wait) {
                        Ok((next, _)) => queue = next,
                        Err(poisoned) => queue = poisoned.into_inner().0,
                    }
                    continue;
                }
                if queue.phase == Phase::Stopped {
                    return;
                }
                if queue.working == 0 {
                    queue.phase = Phase::Idle;
                }
                let Ok(next) = shared.wake.wait(queue) else {
                    return;
                };
                queue = next;
            }
        };
        // A panicking job must not poison the worker or leave its in-flight
        // slot and phase stuck.
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| (processor)(job))) {
            crate::log::error("panic", &format!("worker job panicked: {}", crate::log::panic_message(&*payload)));
        }
        let finished;
        if let Ok(mut queue) = shared.queue.lock() {
            queue.working = queue.working.saturating_sub(1);
            if queue.working == 0 && queue.jobs.is_empty() && queue.phase != Phase::Stopped {
                queue.phase = Phase::Idle;
            }
            finished = queue.working == 0 && queue.jobs.is_empty();
        } else {
            finished = false;
        }
        if finished {
            shared.wake.notify_all();
        }
    }
}

impl<J: Send + 'static> WorkPool<J> {
    /// Wait until idle or `limit` elapses.
    ///
    /// The condition is polled so a panicking job cannot leave the caller
    /// waiting on a missed wake.
    #[cfg(test)]
    fn wait_idle_until(&self, limit: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < limit {
            if self.phase() == PhaseView::Idle {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{PhaseView, Priority, Queued, WorkPool, spawn_detached};
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn drain(jobs: Vec<(u64, Priority)>) -> Vec<u64> {
        let mut heap = BinaryHeap::new();
        let now = Instant::now();
        for (seq, (job, priority)) in jobs.into_iter().enumerate() {
            heap.push(Queued { seq: u64::try_from(seq).expect("small"), job, priority, not_before: now, ready: true });
        }
        let mut order = Vec::new();
        while let Some(queued) = heap.pop() {
            order.push(queued.job);
        }
        order
    }

    fn drain_timed(jobs: Vec<(u64, Priority, Duration)>) -> Vec<u64> {
        let mut heap = BinaryHeap::new();
        let now = Instant::now();
        for (seq, (job, priority, delay)) in jobs.into_iter().enumerate() {
            heap.push(Queued {
                seq: u64::try_from(seq).expect("small"),
                job,
                priority,
                not_before: now + delay,
                ready: delay.is_zero(),
            });
        }
        let mut order = Vec::new();
        while let Some(queued) = heap.pop() {
            order.push(queued.job);
        }
        order
    }

    #[test]
    fn visible_jobs_outrank_the_backlog() {
        let order = drain(vec![
            (1, Priority::Backlog),
            (2, Priority::Visible(4)),
            (3, Priority::Visible(0)),
            (4, Priority::Backlog),
        ]);
        assert_eq!(order, vec![3, 2, 1, 4]);
    }

    #[test]
    fn a_stopped_pool_refuses_work_instead_of_queueing_it() {
        let pool = WorkPool::<u64>::stopped();
        assert_eq!(pool.phase(), PhaseView::Stopped);
        pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        assert_eq!(pool.queued(), 0, "a pool that never started takes no job");
    }

    #[test]
    fn try_new_reports_a_working_pool() {
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(|_: u64| {});
        let mut pool = WorkPool::try_new(1, processor).expect("a worker starts");
        assert_eq!(pool.phase(), PhaseView::Idle);
        pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        pool.wait_idle();
        pool.shutdown();
    }

    #[test]
    fn spawn_detached_runs_one_named_job() {
        let (sender, receiver) = std::sync::mpsc::channel();
        spawn_detached("tfm-test-once", move || {
            let _ = sender.send(std::thread::current().name().map(str::to_owned));
        })
        .expect("a one-shot worker starts");
        let name = receiver.recv_timeout(Duration::from_secs(2)).expect("the job runs");
        assert_eq!(name.as_deref(), Some("tfm-test-once"));
    }

    #[test]
    fn shutdown_stops_the_queue_and_joins_the_workers() {
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(|_: u64| {});
        let mut pool = WorkPool::new(2, processor);
        assert_eq!(pool.phase(), PhaseView::Idle);
        pool.enqueue(1, Priority::Visible(0), Duration::from_millis(150));
        assert_eq!(pool.phase(), PhaseView::Running, "queued or in-flight work is running");
        pool.shutdown();
        assert_eq!(pool.phase(), PhaseView::Stopped);
        pool.enqueue(2, Priority::Backlog, Duration::ZERO);
        assert_eq!(pool.queued(), 0, "a stopped pool refuses work");
    }

    #[test]
    fn detach_leaves_a_blocked_worker_without_joining_it() {
        let (started, started_rx) = std::sync::mpsc::channel::<()>();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |_: u64| {
            let _ = started.send(());
            if let Ok(release_rx) = release_rx.lock() {
                let _ = release_rx.recv();
            }
        });
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        started_rx.recv_timeout(Duration::from_secs(2)).expect("the worker starts the job");

        let started = Instant::now();
        pool.detach();
        assert!(started.elapsed() < Duration::from_secs(1), "detach never waits for the blocked job");
        assert_eq!(pool.phase(), PhaseView::Stopped);
        release.send(()).expect("release the worker");
    }

    #[test]
    fn in_flight_work_holds_the_phase_at_running() {
        let (started, started_rx) = std::sync::mpsc::channel::<()>();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |_: u64| {
            let _ = started.send(());
            if let Ok(release_rx) = release_rx.lock() {
                let _ = release_rx.recv();
            }
        });
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        started_rx.recv_timeout(Duration::from_secs(2)).expect("the worker starts the job");
        assert_eq!(pool.queued(), 0, "the worker popped the job");
        assert_eq!(pool.phase(), PhaseView::Running, "a popped job is still in flight");
        release.send(()).expect("release");
        pool.wait_idle();
        pool.shutdown();
    }

    #[test]
    fn wait_idle_returns_after_a_queued_job_settles() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |job: u64| {
            let _ = sender.send(job);
        });
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(7, Priority::Visible(0), Duration::ZERO);
        pool.wait_idle();
        assert_eq!(receiver.try_recv(), Ok(7), "the queued job ran before idle");
        assert_eq!(pool.phase(), PhaseView::Idle);
        pool.shutdown();
    }

    #[test]
    fn the_same_rank_stays_stable() {
        let order = drain(vec![(1, Priority::Visible(2)), (2, Priority::Visible(2)), (3, Priority::Visible(2))]);
        assert_eq!(order, vec![1, 2, 3], "equal ranks keep enqueue order");
    }

    #[test]
    fn a_panicking_job_does_not_stick_the_pool_or_the_phase() {
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(|job: u64| {
            assert_ne!(job, 1, "the first job panics");
        });
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        pool.enqueue(2, Priority::Visible(0), Duration::ZERO);
        assert!(pool.wait_idle_until(Duration::from_secs(2)), "the good job after the panic still runs");
        assert_eq!(pool.phase(), PhaseView::Idle, "the panic restored the phase");
        assert_eq!(pool.queued(), 0);
        pool.shutdown();
    }

    #[test]
    fn a_ready_visible_job_overtakes_an_earlier_delayed_backlog_job() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |job: u64| {
            let _ = sender.send(job);
        });
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(1, Priority::Backlog, Duration::from_millis(200));
        pool.enqueue(2, Priority::Visible(0), Duration::ZERO);
        assert_eq!(receiver.recv_timeout(Duration::from_secs(2)), Ok(2), "the ready job settles first");
        assert_eq!(receiver.recv_timeout(Duration::from_secs(2)), Ok(1), "the delayed job still runs");
        pool.wait_idle();
        pool.shutdown();
    }

    #[test]
    fn the_earliest_delayed_deadline_outranks_a_later_higher_priority() {
        let order = drain_timed(vec![
            (1, Priority::Backlog, Duration::from_secs(5)),
            (2, Priority::Visible(0), Duration::from_secs(30)),
            (3, Priority::Backlog, Duration::from_secs(1)),
        ]);
        assert_eq!(order, vec![3, 1, 2], "delayed jobs drain by deadline, not by priority");
    }

    #[test]
    fn shutdown_from_a_worker_does_not_join_its_own_thread() {
        let holder: Arc<std::sync::Mutex<Option<WorkPool<u64>>>> = Arc::new(std::sync::Mutex::new(None));
        let weak = Arc::downgrade(&holder);
        let (done, finished) = std::sync::mpsc::channel::<()>();
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |_: u64| {
            // Drop the pool on its own worker: `Drop` runs `shutdown`, which must
            // skip joining the current thread.
            let pool = weak.upgrade().and_then(|holder| holder.lock().ok().and_then(|mut slot| slot.take()));
            drop(pool);
            let _ = done.send(());
        });
        let pool = WorkPool::new(1, processor);
        if let Ok(mut slot) = holder.lock() {
            *slot = Some(pool);
        }
        if let Ok(slot) = holder.lock()
            && let Some(pool) = slot.as_ref()
        {
            pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        }
        assert_eq!(finished.recv_timeout(Duration::from_secs(2)), Ok(()), "the worker survives dropping its own pool");
    }

    #[test]
    fn an_absurd_delay_does_not_panic_the_enqueuer() {
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(|_: u64| {});
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(1, Priority::Backlog, Duration::MAX);
        pool.shutdown();
    }

    #[test]
    fn a_poisoned_queue_still_reports_its_phase() {
        let pool = WorkPool::<u64>::stopped();
        let shared = Arc::clone(&pool.shared);
        let _ = std::thread::spawn(move || {
            let _guard = shared.queue.lock().expect("the queue locks");
            panic!("poison the queue");
        })
        .join();

        assert_eq!(pool.phase(), PhaseView::Stopped, "a poisoned queue reports the stored phase, not idle");
    }

    #[test]
    fn detach_draining_reaps_every_queued_job_without_waiting() {
        let (started, started_rx) = std::sync::mpsc::channel::<()>();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let (done, done_rx) = std::sync::mpsc::channel::<u64>();
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |job: u64| {
            if job == 1 {
                let _ = started.send(());
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv();
                }
            }
            let _ = done.send(job);
        });
        let mut pool = WorkPool::new(1, processor);
        pool.enqueue(1, Priority::Visible(0), Duration::ZERO);
        pool.enqueue(2, Priority::Visible(0), Duration::ZERO);
        started_rx.recv_timeout(Duration::from_secs(2)).expect("the first job starts");
        let started = Instant::now();
        pool.detach_draining();
        assert!(started.elapsed() < Duration::from_secs(1), "detach never joins");
        release.send(()).expect("release the first job");
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)), Ok(1));
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)), Ok(2), "the queued job still runs");
    }

    #[test]
    fn delayed_promotion_keeps_a_pure_order() {
        let now = Instant::now();
        let mut delayed = Queued { seq: 1, job: 1_u64, priority: Priority::Backlog, not_before: now, ready: false };
        let mut ready = Queued { seq: 2, job: 2_u64, priority: Priority::Visible(0), not_before: now, ready: true };
        let before = delayed.cmp(&ready);
        assert_eq!(before, Ordering::Less, "ready outranks delayed");
        delayed.ready = true;
        ready.ready = true;
        assert_eq!(delayed.cmp(&ready), ready.cmp(&delayed).reverse(), "comparison is antisymmetric");
    }
}
