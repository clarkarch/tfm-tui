//! Typed privilege failures and the structured partial-failure record.
//!
//! ## States
//!
//! An [`OpFailure`] is an ordinary message or one [`PrivilegeError`]. The
//! privilege value carries the original [`Errno`], the operation text, and an
//! optional nested cause. A [`PartialFailure`] records what landed, whether the
//! remaining work is only source removal, and keeps the privilege cause.
//!
//! ## Events
//!
//! [`PrivilegeError::classify`] classifies one errno; only `EACCES` and `EPERM`
//! are privilege facts. [`PrivilegeError::from_sudo_stderr`] is the one child
//! boundary that classifies stderr text.
//!
//! ## Invariants
//!
//! - A privilege fact is never inferred from an ordinary failure sentence.
//! - Every wrapper keeps its privilege cause.
//! - A partial move records whether its remaining work is only source removal.

use rustix::io::Errno;
use std::fmt;

/// Why an operation failed, with privilege typed rather than matched as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpFailure {
    /// An ordinary failure message.
    Message(String),
    /// A permission denial carrying the original errno and cause.
    Privilege(PrivilegeError),
}

impl OpFailure {
    /// Builds an ordinary failure.
    #[must_use]
    pub fn message(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    /// Classifies one errno into a privilege error or an ordinary message.
    #[must_use]
    pub fn from_errno(errno: Errno, operation: impl Into<String>) -> Self {
        match PrivilegeError::classify(errno, operation) {
            Some(error) => Self::Privilege(error),
            None => Self::Message(errno.to_string()),
        }
    }

    /// The privilege error, when this is one.
    #[must_use]
    pub const fn privilege(&self) -> Option<&PrivilegeError> {
        match self {
            Self::Privilege(error) => Some(error),
            Self::Message(_) => None,
        }
    }

    /// Whether this failure is a privilege fact.
    #[must_use]
    pub const fn is_privilege(&self) -> bool {
        matches!(self, Self::Privilege(_))
    }

    /// The user-facing text.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Message(message) => message.clone(),
            Self::Privilege(error) => error.to_string(),
        }
    }
}

impl fmt::Display for OpFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(message) => formatter.write_str(message),
            Self::Privilege(error) => error.fmt(formatter),
        }
    }
}

impl From<String> for OpFailure {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for OpFailure {
    fn from(message: &str) -> Self {
        Self::Message(message.to_owned())
    }
}

/// A permission failure with its errno and optional nested cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivilegeError {
    inner: Box<PrivilegeErrorInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrivilegeErrorInner {
    errno: Errno,
    message: String,
    cause: Option<Box<PrivilegeError>>,
}

impl PrivilegeError {
    /// Classifies one errno; only `EACCES` and `EPERM` are privilege failures.
    #[must_use]
    pub fn classify(errno: Errno, message: impl Into<String>) -> Option<Self> {
        matches!(errno, Errno::ACCESS | Errno::PERM)
            .then(|| Self { inner: Box::new(PrivilegeErrorInner { errno, message: message.into(), cause: None }) })
    }

    /// Alias for [`Self::classify`].
    #[must_use]
    pub fn from_errno(errno: Errno, message: impl Into<String>) -> Option<Self> {
        Self::classify(errno, message)
    }

    /// Alias for [`Self::classify`].
    #[must_use]
    pub fn new(errno: Errno, message: impl Into<String>) -> Option<Self> {
        Self::classify(errno, message)
    }

    /// Attaches a nested cause.
    #[must_use]
    pub fn with_cause(mut self, cause: Self) -> Self {
        self.inner.cause = Some(Box::new(cause));
        self
    }

    /// The original errno.
    #[must_use]
    pub const fn errno(&self) -> Errno {
        self.inner.errno
    }

    /// The operation message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.inner.message
    }

    /// Alias for [`Self::message`].
    #[must_use]
    pub fn operation(&self) -> &str {
        &self.inner.message
    }

    /// The nested cause, when one was attached.
    #[must_use]
    pub fn cause(&self) -> Option<&Self> {
        self.inner.cause.as_deref()
    }

    /// Classifies the first stderr lines of a sudo child once.
    ///
    /// Only a permission sentence becomes a privilege fact; `EACCES` is the
    /// default because a child's stderr carries no numeric errno.
    #[must_use]
    pub fn from_sudo_stderr(operation: impl Into<String>, stderr: &str) -> Option<Self> {
        let text = stderr.to_ascii_lowercase();
        let errno = if text.contains("permission denied")
            || text.contains("a password is required")
            || text.contains("authentication is required")
            || text.contains("a terminal is required")
        {
            Errno::ACCESS
        } else if text.contains("operation not permitted") {
            Errno::PERM
        } else {
            return None;
        };
        Self::classify(errno, operation)
    }
}

impl fmt::Display for PrivilegeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.inner.message, self.inner.errno)
    }
}

impl std::error::Error for PrivilegeError {}

/// What remains after a partial operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remaining {
    /// No retryable remaining step; the partial is a report only.
    None,
    /// The destination landed and only the source removal remains.
    SourceRemoval,
}

/// A partial operation report that can carry a privilege cause and remaining step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialFailure {
    /// The user-facing summary sentence.
    pub message: String,
    /// The failure fact, privilege when one caused the partial.
    pub failure: OpFailure,
    /// What remains to retry.
    pub remaining: Remaining,
}

impl PartialFailure {
    /// Builds a report-only partial failure.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        Self { failure: OpFailure::Message(message.clone()), message, remaining: Remaining::None }
    }

    /// Builds a partial failure with a typed failure fact.
    #[must_use]
    pub fn from_failure(message: impl Into<String>, failure: OpFailure, remaining: Remaining) -> Self {
        Self { message: message.into(), failure, remaining }
    }

    /// Builds a partial whose remaining work is only source removal.
    #[must_use]
    pub fn source_removal(message: impl Into<String>, failure: OpFailure) -> Self {
        Self::from_failure(message, failure, Remaining::SourceRemoval)
    }

    /// The privilege cause, when the partial was caused by privilege.
    #[must_use]
    pub const fn privilege(&self) -> Option<&PrivilegeError> {
        self.failure.privilege()
    }

    /// Whether the partial has a privilege cause.
    #[must_use]
    pub const fn is_privilege(&self) -> bool {
        self.failure.is_privilege()
    }
}

impl fmt::Display for PartialFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<String> for PartialFailure {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for PartialFailure {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

#[cfg(test)]
mod tests {
    use super::{OpFailure, PartialFailure, PrivilegeError, Remaining};
    use rustix::io::Errno;

    #[test]
    fn access_and_perm_are_privilege_failures() {
        for errno in [Errno::ACCESS, Errno::PERM] {
            let error = PrivilegeError::classify(errno, "write").expect("a privilege failure");
            assert_eq!(error.errno(), errno);
            assert_eq!(error.message(), "write");
            assert!(OpFailure::from_errno(errno, "write").is_privilege());
        }
    }

    #[test]
    fn another_errno_is_an_ordinary_message() {
        let failure = OpFailure::from_errno(Errno::NOENT, "write");
        assert!(!failure.is_privilege());
        assert_eq!(failure, OpFailure::Message(Errno::NOENT.to_string()));
    }

    #[test]
    fn a_plain_sentence_is_not_a_privilege_fact() {
        let failure = OpFailure::message("Permission denied");
        assert!(!failure.is_privilege());
        assert!(failure.privilege().is_none());
    }

    #[test]
    fn a_wrapped_partial_keeps_its_privilege_cause() {
        let cause = PrivilegeError::classify(Errno::ACCESS, "remove source").expect("privilege");
        let partial = PartialFailure::source_removal(
            "dest landed; couldn't remove the source",
            OpFailure::Privilege(cause.clone()),
        );
        assert_eq!(partial.privilege(), Some(&cause));
        assert_eq!(partial.remaining, Remaining::SourceRemoval);
    }

    #[test]
    fn stderr_classification_happens_once() {
        assert!(PrivilegeError::from_sudo_stderr("copy", "cp: Permission denied\n").is_some());
        assert_eq!(
            PrivilegeError::from_sudo_stderr("copy", "mv: Operation not permitted").map(|error| error.errno()),
            Some(Errno::PERM)
        );
        assert!(PrivilegeError::from_sudo_stderr("copy", "cp: No such file").is_none());
    }

    #[test]
    fn an_expired_cached_timestamp_is_a_privilege_fact() {
        let expired = PrivilegeError::from_sudo_stderr("copy", "sudo: a password is required\n");
        assert_eq!(expired.map(|error| error.errno()), Some(Errno::ACCESS));
        let no_tty = PrivilegeError::from_sudo_stderr(
            "open",
            "sudo: a terminal is required to read the password; either use the -S option",
        );
        assert_eq!(no_tty.map(|error| error.errno()), Some(Errno::ACCESS));
    }
}
