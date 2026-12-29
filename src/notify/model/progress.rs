//! The progress toast payload and its two transitions.
//!
//! ## States
//!
//! A progress toast is a `ToastKind::Progress` in the parent model, so it
//! shares the parent phase machine. [`ProgressStatus`] is its own settled
//! state: `Running`, `Paused`, `Done`, `Failed`, or `Cancelled`.
//!
//! ## Events
//!
//! [`ProgressEvent`] is `Counted`, `Paused`, `Resumed`, or `Settled`.
//! `progress_started` opens a sticky toast; `progress` applies one event.
//!
//! ## Invariants
//!
//! - A fading toast refuses a late progress event and is never resurrected.
//! - A `Done` or `Cancelled` settle turns the sticky toast into a timed one,
//!   keeping pointer and expansion holds and rebuilding only the focus hold.
//! - Every event rewraps the body, so the card follows its sentence.
//! - The parent model owns the stack; this module only mutates one toast.

use super::{Effect, HoldReason, Level, Lifetime, Phase, Toast, ToastId, ToastKind, ToastModel};
use crate::notify::progress::{ProgressSnapshot, ProgressStart};

/// The unit a progress toast counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressUnit {
    /// Bytes.
    Bytes,
    /// Filesystem members.
    Members,
}

/// A settled progress state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressStatus {
    /// Still moving.
    Running,
    /// Blocked at a checkpoint.
    Paused,
    /// Finished successfully.
    Done,
    /// Stopped by a failure.
    Failed,
    /// Stopped by the user.
    Cancelled,
}

/// What a progress toast can ask of its operation.
pub trait ProgressControl: Send + Sync + std::fmt::Debug {
    /// Ask the operation to pause.
    fn pause(&self);
    /// Ask the operation to resume.
    fn resume(&self);
    /// Ask the operation to cancel.
    fn cancel(&self);
    /// Whether the operation is paused.
    fn paused(&self) -> bool;
}

/// One progress model event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressEvent {
    /// New counters.
    Counted {
        /// Completed units.
        done: u64,
        /// The total, when known.
        total: Option<u64>,
    },
    /// The operation paused.
    Paused,
    /// The operation resumed.
    Resumed,
    /// The operation settled.
    Settled(ProgressOutcome),
}

/// How a progress operation settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressOutcome {
    /// Finished.
    Done,
    /// Failed.
    Failed,
    /// Cancelled.
    Cancelled,
}

impl ToastModel {
    /// Start one progress toast.
    pub fn progress_started(&mut self, start: ProgressStart<'_>) -> (ToastId, Vec<Effect>) {
        let ProgressStart { verb, unit, size_units, total, control, width, height, measure } = start;
        self.width = width;
        self.height = height;
        let message = ProgressSnapshot { done: 0, total, unit, size_units }.sentence(&verb, ProgressStatus::Running);
        let body = self.body(&message, 6, measure);
        let incoming =
            u16::try_from(body.compact_rows()).unwrap_or(u16::MAX).saturating_add(6).saturating_add(self.border);
        let mut effects = self.evict_for_capacity(incoming);
        let id = ToastId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.toasts.push(Toast {
            id,
            level: Level::Info,
            title: verb.clone(),
            message,
            body,
            count: 1,
            phase: Phase::Visible { lifetime: Lifetime::Sticky, holds: std::collections::BTreeSet::new() },
            kind: ToastKind::Progress {
                verb,
                done: 0,
                total,
                unit,
                size_units,
                status: ProgressStatus::Running,
                control,
            },
            collapse_generation: 0,
        });
        (id, {
            effects.push(self.bump());
            effects
        })
    }

    /// Apply one progress counter or state event.
    ///
    /// Every event rebuilds the sentence and re-wraps the body, so the card
    /// grows and shrinks with its text.
    pub fn progress(&mut self, id: ToastId, event: ProgressEvent, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        {
            let Some(toast) = self.toasts.get_mut(index) else {
                return Vec::new();
            };
            // A fading toast is already on its way out; a late progress event
            // must not resurrect it with a fresh clock.
            if matches!(toast.phase, Phase::Fading { .. }) {
                return Vec::new();
            }
            let next_generation = toast.timed_generation().map_or(1, |generation| generation.wrapping_add(1));
            let ToastKind::Progress { done, total, status, .. } = &mut toast.kind else {
                return Vec::new();
            };
            match event {
                ProgressEvent::Counted { done: next, total: next_total } => {
                    *done = next;
                    if let Some(next_total) = next_total {
                        *total = Some(next_total);
                    }
                }
                ProgressEvent::Paused => *status = ProgressStatus::Paused,
                ProgressEvent::Resumed => *status = ProgressStatus::Running,
                ProgressEvent::Settled(outcome) => {
                    *status = match outcome {
                        ProgressOutcome::Done => ProgressStatus::Done,
                        ProgressOutcome::Failed => ProgressStatus::Failed,
                        ProgressOutcome::Cancelled => ProgressStatus::Cancelled,
                    };
                    if matches!(outcome, ProgressOutcome::Done | ProgressOutcome::Cancelled) {
                        // Keep pointer and expansion holds; only the focus hold
                        // is rebuilt for the new timed phase.
                        let mut holds = match &toast.phase {
                            Phase::Visible { holds, .. } => holds.clone(),
                            Phase::Fading { .. } => std::collections::BTreeSet::new(),
                        };
                        let _ = holds.remove(&HoldReason::Unfocused);
                        if !self.focused {
                            let _ = holds.insert(HoldReason::Unfocused);
                        }
                        let arm = holds.is_empty();
                        toast.phase = Phase::Visible {
                            lifetime: Lifetime::Timed { remaining_ms: 1000, generation: next_generation },
                            holds,
                        };
                        if arm {
                            effects.push(Effect::ArmExpiry { id, generation: next_generation, after_ms: 1000 });
                        }
                    } else if matches!(outcome, ProgressOutcome::Failed)
                        && matches!(toast.phase, Phase::Visible { lifetime: Lifetime::Timed { .. }, .. })
                    {
                        // A late Failed after a timed settle returns the card to
                        // sticky and retires the old expiry timer.
                        let holds = match &toast.phase {
                            Phase::Visible { holds, .. } => holds.clone(),
                            Phase::Fading { .. } => std::collections::BTreeSet::new(),
                        };
                        toast.phase = Phase::Visible { lifetime: Lifetime::Sticky, holds };
                        effects.push(Effect::CancelExpiry(id));
                    }
                }
            }
        }
        let sentence = self.toasts.get(index).and_then(|toast| match &toast.kind {
            ToastKind::Progress { verb, done, total, unit, size_units, status, .. } => Some(
                ProgressSnapshot { done: *done, total: *total, unit: *unit, size_units: *size_units }
                    .sentence(verb, *status),
            ),
            ToastKind::Plain => None,
        });
        if let Some(sentence) = sentence {
            let body = self.body(&sentence, 6, measure);
            if let Some(toast) = self.toasts.get_mut(index) {
                toast.message = sentence;
                toast.body = body;
            }
        }
        effects.extend(self.evict_over_capacity());
        effects.push(self.bump());
        effects
    }
}
