//! Time.
//!
//! API: [`sleep`].
//!
//! [`sleep`] uses `rustix::thread::nanosleep` and resumes an interrupted sleep,
//! so `std::thread::sleep` stays in tests only.

use rustix::io::Errno;
use rustix::thread::{NanosleepRelativeResult, Timespec, nanosleep};
use std::time::Duration;

/// Sleeps for `duration`.
///
/// An interrupted sleep resumes with the remaining time, because a signal is
/// not a reason to wake early.
///
/// # Errors
///
/// [`Errno::INVAL`] when the duration does not fit a `timespec`. Any other
/// error the kernel reports for `nanosleep`.
pub fn sleep(duration: Duration) -> Result<(), Errno> {
    let mut request = Timespec::try_from(duration).map_err(|_| Errno::INVAL)?;
    loop {
        match nanosleep(&request) {
            NanosleepRelativeResult::Ok => return Ok(()),
            NanosleepRelativeResult::Interrupted(remaining) => request = remaining,
            NanosleepRelativeResult::Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sleep;
    use std::time::{Duration, Instant};

    #[test]
    fn a_short_sleep_returns_after_the_duration() {
        let started = Instant::now();
        sleep(Duration::from_millis(20)).expect("the sleep should finish");
        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn a_zero_sleep_returns_immediately() {
        sleep(Duration::ZERO).expect("a zero sleep should finish");
    }
}
