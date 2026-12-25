//! Toast payload types shared by the model and its progress module.

use super::{DesktopOutcome, Level, ProgressControl, ProgressStatus, ProgressUnit};

/// The plain or progress payload of one toast.
#[derive(Clone)]
pub enum ToastKind {
    /// A title and message.
    Plain,
    /// A long-running operation.
    Progress {
        /// The operation name, such as "Copying".
        verb: String,
        /// How much has completed.
        done: u64,
        /// The total, when one is known.
        total: Option<u64>,
        /// What is counted.
        unit: ProgressUnit,
        /// The global byte-size display units.
        size_units: crate::config::SizeUnits,
        /// The settled or live progress state.
        status: ProgressStatus,
        /// The operation controls.
        control: std::sync::Arc<dyn ProgressControl>,
    },
}

impl std::fmt::Debug for ToastKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plain => formatter.write_str("Plain"),
            Self::Progress { verb, done, total, unit, size_units, status, .. } => formatter
                .debug_struct("Progress")
                .field("verb", verb)
                .field("done", done)
                .field("total", total)
                .field("unit", unit)
                .field("size_units", size_units)
                .field("status", status)
                .finish_non_exhaustive(),
        }
    }
}

/// One toast draft handed to the model.
#[derive(Debug, Clone)]
pub struct ToastDraft {
    /// The severity.
    pub level: Level,
    /// The outcome-bearing title.
    pub title: String,
    /// The wrapped body text.
    pub message: String,
    /// Whether the toast ignores the expiry clock.
    pub sticky: bool,
    /// The desktop outcome, when the caller has one.
    pub outcome: Option<DesktopOutcome>,
}

impl ToastDraft {
    /// Build a plain draft.
    #[must_use]
    pub fn new(level: Level, title: impl Into<String>, message: impl Into<String>) -> Self {
        Self { level, title: title.into(), message: message.into(), sticky: false, outcome: None }
    }

    /// Build one Style B draft: a single sentence with no title.
    #[must_use]
    pub fn sentence(level: Level, text: impl Into<String>) -> Self {
        Self::new(level, "", text)
    }

    /// Mark the draft as sticky.
    #[must_use]
    pub const fn sticky(mut self) -> Self {
        self.sticky = true;
        self
    }

    /// Attach a desktop outcome.
    #[must_use]
    pub const fn with_outcome(mut self, outcome: DesktopOutcome) -> Self {
        self.outcome = Some(outcome);
        self
    }
}
