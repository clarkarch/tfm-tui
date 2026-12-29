//! The operation engine: submission, cancellation, phase ownership, and shutdown.
//!
//! The phase map in [`super::Shared`] is this module's source of truth: an
//! entry is inserted at submit and removed at settle, so a busy query and a
//! shutdown drain read the same owner instead of a parallel flag.

use super::{Engine, EventSink, Job, OpControls, OpEvent, OpHandle, OpId, Outcome, Phase, Shared, process};
use crate::work::{Priority, WorkPool};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
            controls: Mutex::new(HashMap::new()),
            phases: Mutex::new(HashMap::new()),
            devices: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            lifecycle: Mutex::new(false),
        });
        let processor_shared = Arc::clone(&shared);
        let pool = WorkPool::new(workers, Arc::new(move |job| process(&processor_shared, job)));
        Self { pool, shared }
    }

    /// Queues `job` and returns its id.
    ///
    /// An engine that already stopped settles the job `Cancelled` right away.
    pub fn submit(&self, mut job: Job, priority: Priority) -> OpHandle {
        let id = OpId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        job.set_id(id);
        let controls = Arc::new(OpControls::default());
        let handle = OpHandle { id, controls: Arc::clone(&controls) };
        let stopped = match self.shared.lifecycle.lock() {
            Ok(lifecycle) => {
                if *lifecycle {
                    true
                } else {
                    if let Ok(mut current) = self.shared.controls.lock() {
                        let _ = current.insert(id, Arc::clone(&controls));
                    }
                    if let Ok(mut phases) = self.shared.phases.lock() {
                        let _ = phases.insert(id, Phase::Pending);
                    }
                    self.pool.enqueue(job, priority, Duration::ZERO);
                    false
                }
            }
            Err(_) => true,
        };
        if stopped {
            self.settle(id, Outcome::Cancelled);
        }
        handle
    }

    /// Asks the job to stop at its next check.
    ///
    /// Reports whether the id was still unsettled.
    pub fn cancel(&self, id: OpId) -> bool {
        let controls = self.shared.controls.lock().ok().and_then(|current| current.get(&id).map(Arc::clone));
        let Some(controls) = controls else {
            return false;
        };
        controls.cancel();
        true
    }

    /// Settles every pending job `Cancelled` and drops it from the queue.
    ///
    /// Running jobs finish normally.
    pub fn clear(&self) {
        let taking = match self.shared.lifecycle.lock() {
            Ok(_lifecycle) => {
                let taking = self.take_pending();
                self.pool.clear();
                taking
            }
            Err(_) => Vec::new(),
        };
        for id in taking {
            self.settle(id, Outcome::Cancelled);
        }
    }

    /// Settles pending jobs, stops the pool, and joins the workers.
    pub fn shutdown(&mut self) {
        // Serialize registration against stop; cancel every job registered
        // before the stop, then release the lock before joining workers.
        let taking = match self.shared.lifecycle.lock() {
            Ok(mut lifecycle) => {
                *lifecycle = true;
                if let Ok(controls) = self.shared.controls.lock() {
                    for control in controls.values() {
                        control.cancel();
                    }
                }
                self.take_pending()
            }
            Err(_) => Vec::new(),
        };
        self.pool.shutdown();
        for id in taking {
            self.settle(id, Outcome::Cancelled);
        }
    }

    /// Whether any submitted job is pending or running.
    ///
    /// The phase entry exists from [`Self::submit`] until the job settles, so
    /// this covers every job kind. A poisoned lock still yields the map.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        !self.shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty()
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
        if let Ok(mut controls) = self.shared.controls.lock() {
            for id in &taking {
                let _ = controls.remove(id);
            }
        }
        taking
    }

    fn settle(&self, id: OpId, outcome: Outcome) {
        self.shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        self.shared.controls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        (self.shared.sink)(OpEvent::Settled { id, outcome });
    }
}
