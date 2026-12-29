//! Worker-side operation faults and their engine outcome mapping.

use super::{OpFailure, PartialFailure};

/// A worker-side fault: cooperative cancellation or a real error.
#[derive(Debug)]
pub enum Fault {
    /// The job was cancelled.
    Cancelled,
    /// The identity guard no longer matched.
    Skipped,
    /// A deadline expired.
    TimedOut,
    /// Some work landed and some did not.
    Partial(Box<PartialFailure>),
    /// The job failed with a typed failure.
    Failed(OpFailure),
}

impl Fault {
    /// Builds an ordinary message failure.
    pub(crate) fn message(message: impl Into<String>) -> Self {
        Self::Failed(OpFailure::Message(message.into()))
    }

    /// Builds a report-only partial failure.
    pub(crate) fn partial(message: impl Into<String>) -> Self {
        Self::Partial(Box::new(PartialFailure::new(message)))
    }

    /// Maps an errno to a privilege failure for `EACCES`/`EPERM`, else a message.
    #[must_use]
    pub fn from_errno(error: rustix::io::Errno) -> Self {
        Self::Failed(OpFailure::from_errno(error, error.to_string()))
    }
}

impl From<rustix::io::Errno> for Fault {
    fn from(error: rustix::io::Errno) -> Self {
        Self::from_errno(error)
    }
}

pub(super) fn fail(error: rustix::io::Errno) -> Fault {
    Fault::from_errno(error)
}
