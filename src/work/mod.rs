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
//!
//! ## Invariants
//!
//! - A `Visible` job outranks every `Backlog` job.
//! - Ready jobs outrank delayed jobs; a delayed job's `not_before` is absolute.
//! - Jobs of the same rank keep their enqueue order.
//! - A stopped pool refuses work.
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

pub mod cpu;
pub mod gate;

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};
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
}

impl<J> Queued<J> {
    fn ready(&self, now: Instant) -> bool {
        self.not_before <= now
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
        let now = Instant::now();
        self.ready(now)
            .cmp(&other.ready(now))
            .then_with(|| self.priority.rank().cmp(&other.priority.rank()))
            .then_with(|| other.not_before.cmp(&self.not_before))
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

struct Queue<J> {
    jobs: BinaryHeap<Queued<J>>,
    /// Workers that popped a job and have not settled it.
    working: usize,
    phase: Phase,
}

struct Shared<J> {
    queue: Mutex<Queue<J>>,
    wake: Condvar,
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
    #[must_use]
    #[allow(
        clippy::needless_pass_by_value,
        reason = "the pool takes ownership of the processor and hands clones to its workers"
    )]
    pub fn new(workers: usize, processor: Arc<dyn Fn(J) + Send + Sync>) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue { jobs: BinaryHeap::new(), working: 0, phase: Phase::Idle }),
            wake: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(workers.max(1));
        for index in 0..workers.max(1) {
            let worker_shared = Arc::clone(&shared);
            let worker_processor = Arc::clone(&processor);
            if let Ok(handle) = std::thread::Builder::new()
                .name(format!("tfm-work-{index}"))
                .spawn(move || work(&worker_shared, &worker_processor))
            {
                handles.push(handle);
            }
        }
        Self { shared, handles, next_seq: AtomicU64::new(0) }
    }

    /// The running phase.
    #[must_use]
    pub fn phase(&self) -> PhaseView {
        match self.shared.queue.lock().map(|queue| queue.phase) {
            Ok(Phase::Running) => PhaseView::Running,
            Ok(Phase::Stopped) => PhaseView::Stopped,
            Ok(Phase::Idle) | Err(_) => PhaseView::Idle,
        }
    }

    /// The queued job count, excluding jobs in flight.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().map_or(0, |queue| queue.jobs.len())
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
        queue.jobs.push(Queued { seq, job, priority, not_before: Instant::now() + delay });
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

    /// Stop the queue, wake every worker, and join them.
    pub fn shutdown(&mut self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.phase = Phase::Stopped;
            queue.jobs.clear();
        }
        self.shared.wake.notify_all();
        for handle in self.handles.drain(..) {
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
                if queue.phase == Phase::Stopped {
                    return;
                }
                let now = Instant::now();
                if let Some(top) = queue.jobs.peek() {
                    if top.ready(now) {
                        let Some(queued) = queue.jobs.pop() else {
                            continue;
                        };
                        queue.working = queue.working.saturating_add(1);
                        break queued.job;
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
        let _ = catch_unwind(AssertUnwindSafe(|| (processor)(job)));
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
    use super::{PhaseView, Priority, Queued, WorkPool};
    use std::collections::BinaryHeap;
    use std::sync::Arc;
    use std::time::Duration;

    fn drain(jobs: Vec<(u64, Priority)>) -> Vec<u64> {
        let mut heap = BinaryHeap::new();
        let now = std::time::Instant::now();
        for (seq, (job, priority)) in jobs.into_iter().enumerate() {
            heap.push(Queued { seq: u64::try_from(seq).expect("small"), job, priority, not_before: now });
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
}
