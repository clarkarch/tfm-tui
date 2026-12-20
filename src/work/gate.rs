//! A counting gate over a fixed number of decode permits.
//!
//! ## States
//!
//! - `Open` has at least one free permit.
//! - `Closed` has none, so an `acquire` waits.
//!
//! ## Events
//!
//! - `acquire` takes one permit, blocking while none is free.
//! - `release` returns one permit and wakes one waiter.
//!
//! ## Invariants
//!
//! - A released permit is never counted above the construction bound.
//! - The bound is never below the CPU pool's thread count. A thumbnail holds
//!   its permit on the work-pool thread before the CPU task; an icon raster
//!   holds it on the CPU worker that already runs it. With at least one permit
//!   per worker, a waiter can never starve a thread that is holding nothing.
//! - A permit releases on drop, so a failed or panicking decode cannot leak one.

use std::sync::{Arc, Condvar, Mutex, PoisonError};

/// A bounded permit gate that keeps the CPU queue shallow.
#[derive(Debug)]
pub struct Gate {
    permits: Mutex<usize>,
    released: Condvar,
    bound: usize,
}

impl Gate {
    /// Build a gate with `permits` free permits, at least one.
    #[must_use]
    pub fn new(permits: usize) -> Self {
        let bound = permits.max(1);
        Self { permits: Mutex::new(bound), released: Condvar::new(), bound }
    }

    /// Take one permit, waiting while none is free.
    ///
    /// The returned permit releases on drop. A poisoned permit mutex is
    /// recovered, never bypassed, so an acquire and its release stay paired.
    #[must_use]
    pub fn acquire(self: &Arc<Self>) -> Permit {
        let mut permits = self.permits.lock().unwrap_or_else(PoisonError::into_inner);
        while *permits == 0 {
            permits = self.released.wait(permits).unwrap_or_else(PoisonError::into_inner);
        }
        *permits = permits.saturating_sub(1);
        Permit { gate: Arc::clone(self) }
    }

    /// Return one permit and wake one waiter.
    fn release(&self) {
        {
            let mut permits = self.permits.lock().unwrap_or_else(PoisonError::into_inner);
            *permits = permits.saturating_add(1).min(self.bound);
        }
        self.released.notify_one();
    }
}

/// One held permit. Dropping it releases the permit.
#[derive(Debug)]
pub struct Permit {
    gate: Arc<Gate>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.gate.release();
    }
}

#[cfg(test)]
mod tests {
    use super::Gate;
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_third_acquire_waits_for_a_release() {
        let gate = Arc::new(Gate::new(2));
        let first_permit = gate.acquire();
        let _second = gate.acquire();
        let (sender, receiver) = mpsc::channel();
        let worker = Arc::clone(&gate);
        let handle = std::thread::spawn(move || {
            let _permit = worker.acquire();
            let _ = sender.send(());
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err(), "the third acquire waits");
        drop(first_permit);
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok(), "the release unblocks it");
        let _ = handle.join();
    }

    #[test]
    fn a_release_wakes_exactly_one_waiter() {
        let gate = Arc::new(Gate::new(1));
        let held_permit = gate.acquire();
        let (sender, receiver) = mpsc::channel();
        let worker = Arc::clone(&gate);
        let handle = std::thread::spawn(move || {
            let _permit = worker.acquire();
            let _ = sender.send(());
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err(), "the waiter blocks");
        drop(held_permit);
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok(), "one release wakes it");
        let _ = handle.join();
    }

    #[test]
    fn a_poisoned_permit_mutex_still_counts_acquisitions_and_releases() {
        let gate = Arc::new(Gate::new(1));
        let poisoner = Arc::clone(&gate);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.permits.lock().expect("the permits lock");
            panic!("poison the permits");
        })
        .join();

        let permit = gate.acquire();
        assert_eq!(
            *gate.permits.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
            0,
            "the acquire decremented the recovered count"
        );
        drop(permit);
        assert_eq!(
            *gate.permits.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
            1,
            "the release returned it"
        );
    }
}
