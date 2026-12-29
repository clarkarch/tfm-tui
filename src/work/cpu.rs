//! The one bounded CPU pool.
//!
//! ## States
//!
//! - `Running` has a live rayon pool.
//! - `Finished` (drop) stops the pool and joins whatever is still queued.
//!
//! ## Events
//!
//! - `new` builds the pool with a fixed thread count.
//! - `spawn` submits one CPU task and returns at once.
//!
//! ## Invariants
//!
//! - The pool is built once per process, never rayon's global pool.
//! - Every worker is named `tfm-cpu`, so a profile can tell it apart.
//! - A task owns its data and never blocks on a filesystem call.
//! - The thread count is fixed at construction and never grows.
//! - A panicking task is caught and logged, never left to abort the process.

/// A bounded rayon pool for CPU-heavy stages.
pub struct CpuPool {
    pool: rayon::ThreadPool,
}

impl std::fmt::Debug for CpuPool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("CpuPool").field("threads", &self.pool.current_num_threads()).finish_non_exhaustive()
    }
}

impl CpuPool {
    /// Build a pool with `threads` workers, at least one.
    ///
    /// # Panics
    ///
    /// Panics when the OS cannot start a worker thread at startup.
    #[must_use]
    #[allow(clippy::panic, reason = "startup cannot continue without a CPU pool")]
    pub fn new(threads: usize) -> Self {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .thread_name(|_| "tfm-cpu".to_owned())
            .panic_handler(|payload| {
                crate::log::error("panic", &format!("CPU task panicked: {}", crate::log::panic_message(&*payload)));
            })
            .build()
            .unwrap_or_else(|error| panic!("the CPU pool cannot start: {error}"));
        Self { pool }
    }

    /// Submit one task and return without waiting.
    ///
    /// A panicking task is caught and logged instead of reaching rayon's
    /// default abort-on-panic handler.
    pub fn spawn(&self, task: impl FnOnce() + Send + 'static) {
        self.pool.spawn(move || {
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task)) {
                crate::log::error("panic", &format!("CPU task panicked: {}", crate::log::panic_message(&*payload)));
            }
        });
    }

    /// The fixed worker count.
    ///
    /// A permit gate acquired on these workers must never be smaller than this,
    /// or a queued task can wait on a worker that is waiting on a permit.
    #[must_use]
    pub fn threads(&self) -> usize {
        self.pool.current_num_threads()
    }
}

#[cfg(test)]
mod tests {
    use super::CpuPool;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_spawned_task_runs() {
        let pool = CpuPool::new(1);
        let (sender, receiver) = mpsc::channel();
        pool.spawn(move || {
            let _ = sender.send(7_u8);
        });
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).expect("the task runs"), 7);
    }

    #[test]
    fn a_panicking_task_does_not_abort_the_pool() {
        let pool = CpuPool::new(1);
        let (sender, receiver) = mpsc::channel();
        pool.spawn(|| panic!("the first CPU task panics"));
        pool.spawn(move || {
            let _ = sender.send(9_u8);
        });
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).expect("the next task runs"), 9);
    }
}
