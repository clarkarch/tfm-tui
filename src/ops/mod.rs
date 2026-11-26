//! The file-operation engine: queued copies, deletes, and moves.
//!
//! ## States
//!
//! Every submitted job moves through one private phase:
//!
//! - `Pending` is registered by [`Engine::submit`] and waits in the pool.
//! - `Running` is set by the worker before it does any syscall.
//! - `Settled` is the removal from the phase map, paired with exactly one
//!   [`OpEvent::Settled`].
//!
//! The public result of a settled job is an [`Outcome`]: `Done`, `Cancelled`,
//! or `Failed`.
//!
//! ## Events
//!
//! - `submit` allocates an id, registers a cancel flag and a pending phase, and
//!   enqueues the job.
//! - `cancel` flips the job's flag; a pending job then settles `Cancelled`
//!   without touching the filesystem.
//! - `clear` settles every pending job `Cancelled` and drops them from the
//!   queue. Running jobs keep going.
//! - `shutdown` does the same, then stops the pool and joins the workers.
//! - The worker emits `Started`, any number of `Progress`, and one `Settled`.
//! - One `Settled` follows every `submit`, including a submit against a stopped
//!   engine.
//!
//! ## Invariants
//!
//! - A job runs on the engine's bounded pool only, never on the UI thread.
//! - The cancel flag is checked before the first syscall, before every copy
//!   chunk, before every written buffer, and between directory entries.
//! - A cancellation keeps whatever bytes or tree already landed.
//! - A failed child keeps the partial tree and settles the job `Failed`.
//! - The settle path removes the cancel flag and the phase entry.
//! - `copy_file_range` is skipped across devices, and a rejection is cached per
//!   device pair so the pair only pays the failed syscall once.
//! - Copy decisions follow `follow` for the source only: a symlink is copied as
//!   a link unless `follow`, and `force` alone selects overwrite.
//! - A move renames on one device and copies before deleting on two, keeping
//!   the source when the copy fails or is cancelled.

mod copy;
mod delete;
mod r#move;

use crate::work::{Priority, WorkPool};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A submitted operation identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpId(u64);

impl OpId {
    /// Builds an id from a raw counter value.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw counter value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Where an event sink is called from.
pub type EventSink = Arc<dyn Fn(OpEvent) + Send + Sync>;

/// A copy job.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools, reason = "follow and force are independent flags")]
pub struct CopyJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The source path.
    pub from: PathBuf,
    /// The destination path.
    pub to: PathBuf,
    /// Follow a source symlink instead of copying it as a link.
    pub follow: bool,
    /// Overwrite an existing destination instead of failing with `EEXIST`.
    pub force: bool,
}

impl CopyJob {
    /// Builds a copy job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools, reason = "follow and force are independent flags")]
    pub fn new(from: PathBuf, to: PathBuf, follow: bool, force: bool) -> Self {
        Self { id: OpId::new(0), from, to, follow, force }
    }
}

/// A recursive delete job.
#[derive(Clone, Debug)]
pub struct DeleteJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The path to remove.
    pub path: PathBuf,
}

impl DeleteJob {
    /// Builds a delete job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { id: OpId::new(0), path }
    }
}

/// A move job.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools, reason = "follow and force are independent flags")]
pub struct MoveJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The source path.
    pub from: PathBuf,
    /// The destination path.
    pub to: PathBuf,
    /// Follow a source symlink when the move falls back to a copy.
    pub follow: bool,
    /// Overwrite an existing destination instead of failing with `EEXIST`.
    pub force: bool,
}

impl MoveJob {
    /// Builds a move job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools, reason = "follow and force are independent flags")]
    pub fn new(from: PathBuf, to: PathBuf, follow: bool, force: bool) -> Self {
        Self { id: OpId::new(0), from, to, follow, force }
    }
}

/// One queued operation.
#[derive(Clone, Debug)]
pub enum Job {
    /// Copy bytes from one path to another.
    Copy(CopyJob),
    /// Remove a path depth-first.
    Delete(DeleteJob),
    /// Move or rename one path.
    Move(MoveJob),
}

impl Job {
    fn id(&self) -> OpId {
        match self {
            Self::Copy(job) => job.id,
            Self::Delete(job) => job.id,
            Self::Move(job) => job.id,
        }
    }

    fn set_id(&mut self, id: OpId) {
        match self {
            Self::Copy(job) => job.id = id,
            Self::Delete(job) => job.id = id,
            Self::Move(job) => job.id = id,
        }
    }
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The work finished.
    Done,
    /// Cancellation stopped the work; a partial result may remain.
    Cancelled,
    /// The work stopped on an error; a partial result may remain.
    Failed(String),
}

/// What happened to a job. Only `Settled` closes one job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpEvent {
    /// The job left the queue and started working.
    Started {
        /// The job.
        id: OpId,
    },
    /// Bytes copied so far.
    Progress {
        /// The job.
        id: OpId,
        /// Bytes copied so far.
        copied: u64,
        /// The source size seen before the copy began.
        total: u64,
    },
    /// The job ended. Exactly one follows every submit.
    Settled {
        /// The job.
        id: OpId,
        /// How it ended.
        outcome: Outcome,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Pending,
    Running,
}

struct Shared {
    sink: EventSink,
    cancels: Mutex<HashMap<OpId, Arc<AtomicBool>>>,
    phases: Mutex<HashMap<OpId, Phase>>,
    devices: Mutex<HashMap<(u64, u64), bool>>,
    next_id: AtomicU64,
}

/// A fixed worker pool deciding where each job stands.
pub struct Engine {
    pool: WorkPool<Job>,
    shared: Arc<Shared>,
}

impl fmt::Debug for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Engine").field("pool", &self.pool).finish_non_exhaustive()
    }
}

/// A worker-side fault: cooperative cancellation or a real error.
#[derive(Debug)]
enum Fault {
    Cancelled,
    Failed(String),
}

impl Fault {
    fn from_errno(error: rustix::io::Errno) -> Self {
        Self::Failed(error.to_string())
    }
}

impl From<rustix::io::Errno> for Fault {
    fn from(error: rustix::io::Errno) -> Self {
        Self::from_errno(error)
    }
}

fn cancel_check(flag: &AtomicBool) -> Result<(), Fault> {
    if flag.load(Ordering::Acquire) { Err(Fault::Cancelled) } else { Ok(()) }
}

fn fail(error: rustix::io::Errno) -> Fault {
    Fault::from_errno(error)
}

impl Engine {
    /// Spawns an engine with `workers` threads.
    ///
    /// The sink receives every event on a worker thread, so it must not block
    /// on the UI thread.
    #[must_use]
    #[allow(clippy::needless_pass_by_value, reason = "the engine owns the sink and shares it with every worker")]
    pub fn new(workers: usize, sink: EventSink) -> Self {
        let shared = Arc::new(Shared {
            sink,
            cancels: Mutex::new(HashMap::new()),
            phases: Mutex::new(HashMap::new()),
            devices: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        });
        let processor_shared = Arc::clone(&shared);
        let pool = WorkPool::new(workers, Arc::new(move |job| process(&processor_shared, job)));
        Self { pool, shared }
    }

    /// Queues `job` and returns its id.
    ///
    /// An engine that already stopped settles the job `Cancelled` right away.
    pub fn submit(&self, mut job: Job, priority: Priority) -> OpId {
        let id = OpId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        job.set_id(id);
        if self.pool.phase() == crate::work::PhaseView::Stopped {
            self.settle(id, Outcome::Cancelled);
            return id;
        }
        if let Ok(mut cancels) = self.shared.cancels.lock() {
            let _ = cancels.insert(id, Arc::new(AtomicBool::new(false)));
        }
        if let Ok(mut phases) = self.shared.phases.lock() {
            let _ = phases.insert(id, Phase::Pending);
        }
        self.pool.enqueue(job, priority, Duration::ZERO);
        if self.pool.phase() == crate::work::PhaseView::Stopped {
            self.settle_pending(id);
        }
        id
    }

    /// Asks the job to stop at its next check.
    ///
    /// Reports whether the id was still unsettled.
    pub fn cancel(&self, id: OpId) -> bool {
        let flag = self.shared.cancels.lock().ok().and_then(|cancels| cancels.get(&id).map(Arc::clone));
        let Some(flag) = flag else {
            return false;
        };
        flag.store(true, Ordering::Release);
        true
    }

    /// Settles every pending job `Cancelled` and drops it from the queue.
    ///
    /// Running jobs finish normally.
    pub fn clear(&self) {
        let taking = self.take_pending();
        self.pool.clear();
        for id in taking {
            self.settle(id, Outcome::Cancelled);
        }
    }

    /// Settles pending jobs, stops the pool, and joins the workers.
    pub fn shutdown(&mut self) {
        let taking = self.take_pending();
        self.pool.shutdown();
        for id in taking {
            self.settle(id, Outcome::Cancelled);
        }
    }

    fn take_pending(&self) -> Vec<OpId> {
        let Ok(mut phases) = self.shared.phases.lock() else {
            return Vec::new();
        };
        let taking: Vec<OpId> =
            phases.iter().filter_map(|(id, phase)| (*phase == Phase::Pending).then_some(*id)).collect();
        for id in &taking {
            let _ = phases.remove(id);
        }
        drop(phases);
        if let Ok(mut cancels) = self.shared.cancels.lock() {
            for id in &taking {
                let _ = cancels.remove(id);
            }
        }
        taking
    }

    fn settle_pending(&self, id: OpId) {
        let Ok(mut phases) = self.shared.phases.lock() else {
            return;
        };
        if phases.get(&id) != Some(&Phase::Pending) {
            return;
        }
        let _ = phases.remove(&id);
        drop(phases);
        if let Ok(mut cancels) = self.shared.cancels.lock() {
            let _ = cancels.remove(&id);
        }
        (self.shared.sink)(OpEvent::Settled { id, outcome: Outcome::Cancelled });
    }

    fn settle(&self, id: OpId, outcome: Outcome) {
        let _ = self.shared.phases.lock().map(|mut phases| phases.remove(&id));
        let _ = self.shared.cancels.lock().map(|mut cancels| cancels.remove(&id));
        (self.shared.sink)(OpEvent::Settled { id, outcome });
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn process(shared: &Arc<Shared>, job: Job) {
    let id = job.id();
    let flag = shared.cancels.lock().ok().and_then(|cancels| cancels.get(&id).map(Arc::clone));
    let Some(flag) = flag else {
        return;
    };
    let started = shared.phases.lock().is_ok_and(|mut phases| match phases.get_mut(&id) {
        Some(phase) if *phase == Phase::Pending => {
            *phase = Phase::Running;
            true
        }
        _ => false,
    });
    if !started {
        return;
    }
    if flag.load(Ordering::Acquire) {
        settle(shared, id, Outcome::Cancelled);
        return;
    }
    (shared.sink)(OpEvent::Started { id });

    let result = match job {
        Job::Copy(job) => copy::run(&shared.sink, &shared.devices, &flag, &job),
        Job::Delete(job) => delete::run(&flag, &job),
        Job::Move(job) => r#move::run(&shared.sink, &shared.devices, &flag, &job),
    };
    let outcome = match result {
        Ok(()) if flag.load(Ordering::Acquire) => Outcome::Cancelled,
        Ok(()) => Outcome::Done,
        Err(Fault::Cancelled) => Outcome::Cancelled,
        Err(Fault::Failed(message)) => Outcome::Failed(message),
    };
    settle(shared, id, outcome);
}

fn settle(shared: &Shared, id: OpId, outcome: Outcome) {
    let _ = shared.phases.lock().map(|mut phases| phases.remove(&id));
    let _ = shared.cancels.lock().map(|mut cancels| cancels.remove(&id));
    (shared.sink)(OpEvent::Settled { id, outcome });
}

/// Splits a path into its parent directory and its final name.
///
/// An empty parent becomes `.`, so a bare relative name still opens.
fn split(path: &std::path::Path) -> Result<(PathBuf, PathBuf), Fault> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let Some(name) = path.file_name() else {
        return Err(Fault::Failed(format!("no name in {}", path.display())));
    };
    Ok((parent, PathBuf::from(name)))
}

#[cfg(test)]
mod tests;
