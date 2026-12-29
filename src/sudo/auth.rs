//! Credential gate state and event types.
//!
//! ## States
//!
//! - [`CredentialState::Idle`] has no active request and no prompt open.
//! - `Checking { waiters }` has the cached `sudo -n true` probe running.
//! - `Prompting { waiters, attempts, error }` has the password dialog open.
//! - `Validating { waiters, attempts }` has one submitted password in flight.
//!
//! ## Events
//!
//! `Need` queues a waiter and starts a probe from `Idle`; `Cached` resolves on a
//! cached hit, prompts on a miss, and `CachedFailed` resolves denied on a
//! timeout or probe error; `SubmitPassword` moves `Prompting` to `Validating`;
//! `Validated` grants or counts a failed attempt; `Cancel` and `Unavailable`
//! close with denial.
//!
//! ## Invariants
//!
//! - At most one probe, validation, and prompt is active at a time.
//! - Every waiter resolves exactly once.
//! - The password is never carried by a waiter.

use crate::fs::location::Location;
use crate::panes::layout::PaneSide;
use std::path::PathBuf;

/// The result of the cached credential probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// A cached sudo timestamp exists.
    Cached,
    /// Sudo ran and needs a password.
    NeedsAuth,
    /// The sudo binary could not start.
    Unavailable,
    /// The probe exceeded its deadline.
    TimedOut,
    /// Cancellation stopped the probe.
    Cancelled,
    /// The probe failed with a message.
    Failed(String),
}

/// The result of one password validation child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidateOutcome {
    /// The password authenticated.
    Valid,
    /// Sudo rejected the password.
    AuthFailed(String),
    /// The sudo binary could not start.
    Unavailable,
    /// The validation exceeded its deadline.
    TimedOut,
    /// Cancellation stopped the validation.
    Cancelled,
    /// The validation failed with a message.
    Failed(String),
}

/// One requester waiting for authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiter {
    /// Retry the prepared entries of one batch.
    RetryBatch(u64),
    /// Change one Properties permission mode under its dialog generation.
    Chmod {
        /// The Properties dialog generation.
        generation: u64,
        /// The target path.
        path: PathBuf,
        /// The requested mode.
        mode: u32,
    },
    /// Open one path in the default application.
    OpenDefault {
        /// The target path.
        path: PathBuf,
    },
    /// Open one path with a chosen desktop application.
    OpenWith {
        /// The target path.
        path: PathBuf,
        /// The chosen `.desktop` file.
        desktop_file: PathBuf,
        /// The application name for messages.
        app_name: String,
    },
    /// Relist one directory after privilege authorization.
    Relist {
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The screening listing generation.
        generation: u64,
        /// The directory location.
        location: Location,
        /// The errno that denied the native read.
        source: rustix::io::Errno,
    },
}

/// What one waiter receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// Authorization succeeded.
    Granted,
    /// The user cancelled, attempts ran out, or sudo is unavailable.
    Denied,
}

/// One resolved waiter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The requester.
    pub waiter: Waiter,
    /// Its outcome.
    pub result: Grant,
}

/// The credential gate phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialState {
    /// Nothing active.
    Idle,
    /// Cached probe running.
    Checking {
        /// Waiting requesters.
        waiters: Vec<Waiter>,
    },
    /// Password dialog open.
    Prompting {
        /// Waiting requesters.
        waiters: Vec<Waiter>,
        /// Failed attempts so far.
        attempts: u32,
        /// The one stable error line.
        error: Option<String>,
    },
    /// Password validation running.
    Validating {
        /// Waiting requesters.
        waiters: Vec<Waiter>,
        /// Failed attempts before this validation.
        attempts: u32,
    },
}

impl CredentialState {
    /// The waiting requesters.
    #[must_use]
    pub fn waiters(&self) -> &[Waiter] {
        match self {
            Self::Idle => &[],
            Self::Checking { waiters } | Self::Prompting { waiters, .. } | Self::Validating { waiters, .. } => waiters,
        }
    }

    /// Whether the state has waiters.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }
}

/// An event the gate consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialEvent {
    /// A requester needs authorization.
    Need {
        /// The requester.
        waiter: Waiter,
    },
    /// The cached probe finished: `true` means a timestamp exists.
    Cached {
        /// Whether `sudo -n true` succeeded.
        ok: bool,
    },
    /// The cached probe timed out or failed.
    CachedFailed {
        /// Why it failed.
        outcome: ProbeOutcome,
    },
    /// The user submitted the password dialog.
    SubmitPassword,
    /// Password validation finished: `true` means accepted.
    Validated {
        /// Whether sudo accepted the password.
        ok: bool,
    },
    /// The user cancelled the prompt.
    Cancel,
    /// The sudo binary is unavailable.
    Unavailable,
}

/// What the runtime adapter must do after one transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialEffect {
    /// Start the cached probe worker.
    StartProbe,
    /// Open the password dialog.
    ShowPrompt {
        /// Failed attempts so far.
        attempts: u32,
        /// The stable error line, if any.
        error: Option<String>,
    },
    /// Update the open dialog with a new attempt count or error.
    UpdatePrompt {
        /// Failed attempts so far.
        attempts: u32,
        /// The stable error line, if any.
        error: Option<String>,
    },
    /// Close the password dialog.
    HidePrompt,
    /// Start the validation worker with the current dialog draft.
    StartValidation,
    /// Deliver one resolution.
    Resolve(Resolution),
    /// Toast that sudo is unavailable, once.
    ToastUnavailable,
}
