//! The non-blocking shell notice shown above the workspace.
//!
//! ## States
//!
//! `ShellNoticeKind` is exactly one of `Startup`, `Operation`, or `SaveError`.
//!
//! ## Invariants
//!
//! - A notice carries exactly one message and one source kind.
//! - The kind is the only thing that decides how the row is styled.

/// The source of a non-blocking shell notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellNoticeKind {
    /// A warning captured during startup.
    Startup,
    /// Feedback for a user-triggered operation or refusal.
    Operation,
    /// A Settings save failure.
    SaveError,
}

/// A non-blocking message shown above the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellNotice {
    /// The message shown to the user.
    pub(crate) message: String,
    /// The notice source.
    pub(crate) kind: ShellNoticeKind,
}
