//! The pure toast stack model.
//!
//! ## States
//!
//! - `Phase::Visible { lifetime, holds }` is an on-screen toast.
//! - `Lifetime::Timed { remaining_ms, generation }` runs an expiry timer.
//!   `Lifetime::Sticky` has no expiry clock.
//! - `Phase::Fading { token }` is on screen, has no clock, and waits for the
//!   view's fade to finish.
//!
//! A live toast is exactly one of `ToastKind::Plain` or `ToastKind::Progress`.
//! `holds` is a sorted set; an empty set means the expiry clock runs, and
//! `Expanded` is a hold so the body row count is read from the set.
//!
//! ## Events
//!
//! `push`, `hold`, `release`, `toggle_expand`, `collapse`, `expire`,
//! `dismiss`, `dismiss_all`, `clear`, `fade_finished`, `relayout`,
//! `focus_changed`, and `progress`.
//!
//! ## Invariants
//!
//! - A repeating level, title, and message coalesces into one toast with a
//!   count instead of a duplicate.
//! - A toast exists in exactly one phase. A fading toast keeps no timer, no
//!   holds, and no progress controls.
//! - Every expiry and collapse timer carries the generation that armed it.
//! - A held toast keeps its remaining time frozen and resumes with that value.
//! - A sticky toast never auto-dismisses. The cap only evicts a sticky toast
//!   when every visible toast is sticky.
//! - The cap counts visible toasts, never a fading one, and evicts the oldest
//!   non-sticky toast as overflow.
//! - Overflow resets when the stack becomes empty.
//! - An expanded body is capped at the smaller of 12 rows and half the
//!   viewport minus the card chrome.
//! - `clear` removes every toast and every timer immediately.

mod geometry;

use super::desktop::DesktopOutcome;
use super::progress::{ProgressSnapshot, ProgressStart};
use crate::config::notification::{BarStyle, ToastPosition};

/// The visual and severity level of one toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Neutral information.
    Info,
    /// A completed outcome.
    Success,
    /// A failure.
    Error,
}

/// One toast identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ToastId(u64);

impl ToastId {
    /// The raw counter value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Build an id from a raw counter value.
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// Why a live toast is held still.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HoldReason {
    /// The pointer is over the toast.
    Pointer,
    /// The body is expanded.
    Expanded,
    /// The terminal is unfocused.
    Unfocused,
}

/// The expiry clock of a visible toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifetime {
    /// The toast expires after the remaining milliseconds.
    Timed {
        /// The milliseconds still owed.
        remaining_ms: u64,
        /// The generation the next timer must carry.
        generation: u64,
    },
    /// The toast never expires on its own.
    Sticky,
}

/// One toast phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// On screen with its clock and holds.
    Visible {
        /// The expiry clock.
        lifetime: Lifetime,
        /// The sorted hold reasons.
        holds: std::collections::BTreeSet<HoldReason>,
    },
    /// On screen and waiting for the view to finish fading.
    Fading {
        /// The fade token the completion must echo.
        token: u64,
    },
}

/// The pre-wrapped body of one toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastBody {
    full_lines: Vec<String>,
    compact_rows: usize,
    expanded_rows: usize,
    can_expand: bool,
}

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
            Self::Progress { verb, done, total, unit, status, .. } => formatter
                .debug_struct("Progress")
                .field("verb", verb)
                .field("done", done)
                .field("total", total)
                .field("unit", unit)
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

/// One stack entry.
#[derive(Debug, Clone)]
pub struct Toast {
    id: ToastId,
    level: Level,
    title: String,
    message: String,
    body: ToastBody,
    count: u32,
    phase: Phase,
    kind: ToastKind,
    collapse_generation: u64,
}

impl Toast {
    /// The identity.
    #[must_use]
    pub const fn id(&self) -> ToastId {
        self.id
    }

    /// The severity.
    #[must_use]
    pub const fn level(&self) -> Level {
        self.level
    }

    /// The title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The full body text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The coalesced repeat count.
    #[must_use]
    pub const fn count(&self) -> u32 {
        self.count
    }

    /// The phase.
    #[must_use]
    pub const fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The plain or progress payload.
    #[must_use]
    pub const fn kind(&self) -> &ToastKind {
        &self.kind
    }

    /// The pre-wrapped body.
    #[must_use]
    pub const fn body(&self) -> &ToastBody {
        &self.body
    }

    /// Whether the body is expanded.
    #[must_use]
    pub fn expanded(&self) -> bool {
        match &self.phase {
            Phase::Visible { holds, .. } => holds.contains(&HoldReason::Expanded),
            Phase::Fading { .. } => false,
        }
    }

    fn visible(&self) -> bool {
        matches!(self.phase, Phase::Visible { .. })
    }

    fn holds_empty(&self) -> bool {
        match &self.phase {
            Phase::Visible { holds, .. } => holds.is_empty(),
            Phase::Fading { .. } => true,
        }
    }

    fn timed_generation(&self) -> Option<u64> {
        match &self.phase {
            Phase::Visible { lifetime: Lifetime::Timed { generation, .. }, .. } => Some(*generation),
            Phase::Visible { lifetime: Lifetime::Sticky, .. } | Phase::Fading { .. } => None,
        }
    }
}

/// The model effect the runtime must apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Repaint the stack and the overflow row.
    Sync,
    /// Arm the expiry timer.
    ArmExpiry {
        /// The toast.
        id: ToastId,
        /// The generation the timer must carry.
        generation: u64,
        /// The delay in milliseconds.
        after_ms: u64,
    },
    /// Cancel the expiry timer.
    CancelExpiry(ToastId),
    /// Arm the expanded collapse timeout.
    ArmCollapse {
        /// The toast.
        id: ToastId,
        /// The generation the timer must carry.
        generation: u64,
        /// The delay in milliseconds.
        after_ms: u64,
    },
    /// Cancel the collapse timeout.
    CancelCollapse(ToastId),
    /// Start the fade for one token.
    Fade {
        /// The toast.
        id: ToastId,
        /// The token the completion must echo.
        token: u64,
        /// Whether the view animates the fade.
        animated: bool,
    },
    /// Remove one toast from the mounted view.
    Removed(ToastId),
    /// The overflow count changed.
    OverflowChanged,
    /// Send one desktop notice.
    DesktopNotice {
        /// The notice title.
        title: String,
        /// The notice body.
        message: String,
    },
}

/// The pure stack owner.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "animation and focus are independent live inputs")]
pub struct ToastModel {
    toasts: Vec<Toast>,
    overflow: u32,
    next_id: u64,
    next_token: u64,
    revision: u64,
    width: u16,
    height: u16,
    border: u16,
    duration_ms: u64,
    animation: bool,
    focused: bool,
    position: ToastPosition,
    show_icons: bool,
    bar_style: BarStyle,
}

impl Default for ToastModel {
    fn default() -> Self {
        Self {
            toasts: Vec::new(),
            overflow: 0,
            next_id: 1,
            next_token: 1,
            revision: 0,
            width: 80,
            height: 24,
            border: 0,
            duration_ms: 3000,
            animation: true,
            focused: true,
            position: ToastPosition::TopRight,
            show_icons: false,
            bar_style: BarStyle::Blocks,
        }
    }
}

impl ToastModel {
    /// The compact body row cap.
    pub const COMPACT_ROWS: usize = 3;
    /// The absolute expanded body row cap.
    pub const EXPANDED_ROWS: usize = 12;
    /// The expanded collapse timeout.
    pub const COLLAPSE_MS: u64 = 30_000;
    /// The maximum visible toasts.
    pub const MAX_VISIBLE: usize = 5;
    /// The icon column width in cells.
    pub const ICON_WIDTH: u16 = 2;
    /// The gap between the icon column and the text column.
    pub const ICON_GAP: u16 = 1;

    /// Replace the duration new toasts receive.
    pub fn set_duration(&mut self, duration_ms: u64) {
        self.duration_ms = duration_ms;
    }

    /// Replace the motion setting.
    pub fn set_animation(&mut self, animation: bool) {
        self.animation = animation;
    }

    /// The live motion setting, for tests.
    #[cfg(test)]
    pub(super) const fn animation(&self) -> bool {
        self.animation
    }

    /// Replace the focus state.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Replace the stack corner.
    pub fn set_position(&mut self, position: ToastPosition) {
        if self.position != position {
            self.position = position;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Replace the icon column flag.
    ///
    /// The flag changes the text budget, so the existing bodies keep their old
    /// wrap until the next push, relayout, or border change re-wraps them.
    pub fn set_show_icons(&mut self, show_icons: bool) {
        if self.show_icons != show_icons {
            self.show_icons = show_icons;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Replace the progress bar glyph pair.
    pub fn set_bar_style(&mut self, bar_style: BarStyle) {
        if self.bar_style != bar_style {
            self.bar_style = bar_style;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// The stack corner.
    #[must_use]
    pub const fn position(&self) -> ToastPosition {
        self.position
    }

    /// Whether the level icon column is shown.
    #[must_use]
    pub const fn show_icons(&self) -> bool {
        self.show_icons
    }

    /// The progress bar glyph pair.
    #[must_use]
    pub const fn bar_style(&self) -> BarStyle {
        self.bar_style
    }

    /// The current model revision.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// The overflow count.
    #[must_use]
    pub const fn overflow(&self) -> u32 {
        self.overflow
    }

    /// Whether any toast is visible or fading.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        !self.toasts.is_empty()
    }

    /// The newest visible toast.
    #[must_use]
    pub fn newest_visible(&self) -> Option<ToastId> {
        self.toasts.iter().rev().find(|toast| toast.visible()).map(|toast| toast.id)
    }

    /// Every toast in stack order.
    #[must_use]
    pub fn toasts(&self) -> &[Toast] {
        &self.toasts
    }

    /// Set the border chrome in cells and re-wrap every body.
    ///
    /// The border changes the text budget and the card height, so the stack
    /// rewraps and re-caps in the same step.
    pub fn set_border(&mut self, border: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        if self.border == border {
            return Vec::new();
        }
        self.border = border;
        self.rewrap(measure)
    }

    fn bump(&mut self) -> Effect {
        self.revision = self.revision.wrapping_add(1);
        Effect::Sync
    }

    fn find(&self, id: ToastId) -> Option<usize> {
        self.toasts.iter().position(|toast| toast.id == id)
    }

    /// Make room for one new toast.
    ///
    /// Only visible toasts count against the cap, so a fading one never costs
    /// another its slot. The oldest non-sticky, non-error toast leaves first,
    /// then the oldest non-sticky error, and only then a sticky toast. If every
    /// entry is sticky the oldest one still leaves so a new toast always fits.
    fn evict_for_capacity(&mut self, incoming_rows: u16) -> Vec<Effect> {
        let mut effects = Vec::new();
        while self.toasts.iter().filter(|toast| toast.visible()).count() >= self.cap_with(incoming_rows) {
            let evicted = self
                .toasts
                .iter()
                .position(|toast| {
                    toast.visible()
                        && toast.level != Level::Error
                        && !matches!(toast.phase, Phase::Visible { lifetime: Lifetime::Sticky, .. })
                })
                .or_else(|| {
                    self.toasts.iter().position(|toast| {
                        toast.visible() && !matches!(toast.phase, Phase::Visible { lifetime: Lifetime::Sticky, .. })
                    })
                })
                .or_else(|| self.toasts.iter().position(Toast::visible));
            let Some(index) = evicted else {
                break;
            };
            let toast = self.toasts.remove(index);
            self.overflow = self.overflow.saturating_add(1);
            effects.push(Effect::CancelExpiry(toast.id));
            effects.push(Effect::CancelCollapse(toast.id));
            effects.push(Effect::Removed(toast.id));
            effects.push(Effect::OverflowChanged);
        }
        effects
    }

    /// Push one draft: coalesce, enforce the cap, wrap, and arm.
    pub fn push(&mut self, draft: ToastDraft, width: u16, height: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        self.width = width;
        self.height = height;
        if let Some(index) = self.toasts.iter().position(|toast| {
            toast.visible()
                && matches!(toast.kind, ToastKind::Plain)
                && toast.level == draft.level
                && toast.title == draft.title
                && toast.message == draft.message
        }) {
            let mut effects = Vec::new();
            let (text, fixed) = {
                let Some(toast) = self.toasts.get_mut(index) else {
                    return effects;
                };
                toast.count = toast.count.saturating_add(1);
                (toast.body_text(), toast.fixed_rows())
            };
            let body = self.body(&text, fixed, measure);
            let Some(toast) = self.toasts.get_mut(index) else {
                return effects;
            };
            toast.body = body;
            if let Phase::Visible { lifetime: Lifetime::Timed { remaining_ms, generation }, holds } = &mut toast.phase {
                *remaining_ms = self.duration_ms;
                *generation = generation.wrapping_add(1);
                let generation = *generation;
                if holds.is_empty() {
                    effects.push(Effect::ArmExpiry { id: toast.id, generation, after_ms: self.duration_ms });
                } else {
                    effects.push(Effect::CancelExpiry(toast.id));
                }
            }
            if toast.expanded() {
                toast.collapse_generation = toast.collapse_generation.wrapping_add(1);
                effects.push(Effect::ArmCollapse {
                    id: toast.id,
                    generation: toast.collapse_generation,
                    after_ms: Self::COLLAPSE_MS,
                });
            }
            effects.push(self.bump());
            return effects;
        }

        let fixed = if draft.title.is_empty() { 2 } else { 3 };
        let body = self.body(&draft.message, fixed, measure);
        let incoming =
            u16::try_from(body.compact_rows()).unwrap_or(u16::MAX).saturating_add(fixed).saturating_add(self.border);
        let mut effects = self.evict_for_capacity(incoming);

        let id = ToastId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        let lifetime = if draft.sticky {
            Lifetime::Sticky
        } else {
            Lifetime::Timed { remaining_ms: self.duration_ms, generation: 1 }
        };
        let kind = ToastKind::Plain;
        let mut holds = std::collections::BTreeSet::new();
        if !self.focused {
            let _ = holds.insert(HoldReason::Unfocused);
        }
        self.toasts.push(Toast {
            id,
            level: draft.level,
            title: draft.title,
            message: draft.message,
            body,
            count: 1,
            phase: Phase::Visible { lifetime, holds },
            kind,
            collapse_generation: 0,
        });
        if !draft.sticky && self.focused {
            effects.push(Effect::ArmExpiry { id, generation: 1, after_ms: self.duration_ms });
        }
        effects.push(self.bump());
        effects
    }

    /// Add one hold reason. The first reason cancels the expiry clock.
    pub fn hold(&mut self, id: ToastId, reason: HoldReason, remaining_ms: u64) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        if !self.toasts.get(index).is_some_and(Toast::visible) {
            return Vec::new();
        }
        let Some(toast) = self.toasts.get_mut(index) else {
            return Vec::new();
        };
        let Phase::Visible { lifetime: Lifetime::Timed { remaining_ms: remaining, .. }, holds } = &mut toast.phase
        else {
            return Vec::new();
        };
        if !holds.insert(reason) {
            return Vec::new();
        }
        *remaining = (*remaining).min(remaining_ms);
        vec![Effect::CancelExpiry(id), self.bump()]
    }

    /// Remove one hold reason. Emptying the set resumes the frozen remainder.
    pub fn release(&mut self, id: ToastId, reason: HoldReason) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        let Some(toast) = self.toasts.get_mut(index) else {
            return Vec::new();
        };
        let Phase::Visible { lifetime: Lifetime::Timed { remaining_ms, generation }, holds } = &mut toast.phase else {
            return Vec::new();
        };
        if !holds.remove(&reason) || !holds.is_empty() {
            return Vec::new();
        }
        *generation = generation.wrapping_add(1);
        let generation = *generation;
        let after_ms = *remaining_ms;
        vec![Effect::ArmExpiry { id, generation, after_ms }, self.bump()]
    }

    /// Expand or collapse a cut toast.
    pub fn toggle_expand(&mut self, id: ToastId) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        let Some(toast) = self.toasts.get_mut(index) else {
            return Vec::new();
        };
        if !toast.body.can_expand() || !toast.visible() {
            return Vec::new();
        }
        if toast.expanded() {
            return self.collapse(id, None);
        }
        toast.collapse_generation = toast.collapse_generation.wrapping_add(1);
        let generation = toast.collapse_generation;
        let Phase::Visible { holds, .. } = &mut toast.phase else {
            return Vec::new();
        };
        holds.insert(HoldReason::Expanded);
        vec![
            Effect::CancelExpiry(id),
            Effect::CancelCollapse(id),
            Effect::ArmCollapse { id, generation, after_ms: Self::COLLAPSE_MS },
            self.bump(),
        ]
    }

    /// Fold an expanded toast after the hold timeout, or on request.
    pub fn collapse(&mut self, id: ToastId, generation: Option<u64>) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        let Some(toast) = self.toasts.get_mut(index) else {
            return Vec::new();
        };
        if generation.is_some_and(|generation| toast.collapse_generation != generation) {
            return Vec::new();
        }
        let Phase::Visible { lifetime, holds } = &mut toast.phase else {
            return Vec::new();
        };
        if !holds.remove(&HoldReason::Expanded) {
            return Vec::new();
        }
        let mut effects = vec![Effect::CancelCollapse(id)];
        if holds.is_empty()
            && let Lifetime::Timed { remaining_ms, generation } = lifetime
        {
            *generation = generation.wrapping_add(1);
            let generation = *generation;
            let after_ms = *remaining_ms;
            effects.push(Effect::ArmExpiry { id, generation, after_ms });
        }
        effects.push(self.bump());
        effects
    }

    /// Start the fade when the generation still owns the clock.
    pub fn expire(&mut self, id: ToastId, generation: u64) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        let Some(toast) = self.toasts.get_mut(index) else {
            return Vec::new();
        };
        if toast.timed_generation() != Some(generation) || !toast.holds_empty() {
            return Vec::new();
        }
        self.start_fade(index)
    }

    /// Dismiss one toast.
    pub fn dismiss(&mut self, id: ToastId) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        if !self.toasts.get(index).is_some_and(Toast::visible) {
            return Vec::new();
        }
        self.start_fade(index)
    }

    /// Dismiss every toast.
    pub fn dismiss_all(&mut self) -> Vec<Effect> {
        let ids: Vec<ToastId> = self.toasts.iter().filter(|toast| toast.visible()).map(|toast| toast.id).collect();
        let mut effects = Vec::new();
        for id in ids {
            effects.extend(self.dismiss(id));
        }
        effects
    }

    /// Remove every toast and timer immediately.
    pub fn clear(&mut self) -> Vec<Effect> {
        let ids: Vec<ToastId> = self.toasts.iter().map(|toast| toast.id).collect();
        let mut effects = Vec::new();
        for id in &ids {
            effects.push(Effect::CancelExpiry(*id));
            effects.push(Effect::CancelCollapse(*id));
            effects.push(Effect::Removed(*id));
        }
        self.toasts.clear();
        self.overflow = 0;
        effects.push(Effect::OverflowChanged);
        effects.push(self.bump());
        effects
    }

    /// Finish one fade.
    pub fn fade_finished(&mut self, id: ToastId, token: u64) -> Vec<Effect> {
        let Some(index) = self.find(id) else {
            return Vec::new();
        };
        if self.toasts.get(index).map(|toast| &toast.phase) != Some(&Phase::Fading { token }) {
            return Vec::new();
        }
        self.toasts.remove(index);
        let mut effects = vec![Effect::Removed(id), self.bump()];
        if self.toasts.is_empty() {
            self.overflow = 0;
            effects.push(Effect::OverflowChanged);
        }
        effects
    }

    /// Re-wrap every body for a new viewport.
    pub fn relayout(&mut self, width: u16, height: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        if self.width == width && self.height == height {
            return Vec::new();
        }
        self.width = width;
        self.height = height;
        self.rewrap(measure)
    }

    /// Hold or release every visible toast for a focus change.
    ///
    /// `remaining` supplies the live remainder for each toast so an unfocus
    /// after time passed freezes the real clock, not the original duration.
    pub fn focus_changed(&mut self, focused: bool, remaining: &dyn Fn(ToastId) -> u64) -> Vec<Effect> {
        self.focused = focused;
        let ids: Vec<ToastId> = self.toasts.iter().filter(|toast| toast.visible()).map(|toast| toast.id).collect();
        let mut effects = Vec::new();
        for id in ids {
            effects.extend(if focused {
                self.release(id, HoldReason::Unfocused)
            } else {
                self.hold(id, HoldReason::Unfocused, remaining(id))
            });
        }
        effects
    }

    /// The frozen remainder of a timed toast.
    #[must_use]
    pub fn remaining_ms(&self, id: ToastId) -> Option<u64> {
        let toast = self.toasts.iter().find(|toast| toast.id == id)?;
        match &toast.phase {
            Phase::Visible { lifetime: Lifetime::Timed { remaining_ms, .. }, .. } => Some(*remaining_ms),
            Phase::Visible { lifetime: Lifetime::Sticky, .. } | Phase::Fading { .. } => None,
        }
    }

    /// Start one progress toast.
    pub fn progress_started(&mut self, start: ProgressStart<'_>) -> (ToastId, Vec<Effect>) {
        let ProgressStart { verb, unit, total, control, width, height, measure } = start;
        self.width = width;
        self.height = height;
        let message = ProgressSnapshot { done: 0, total, unit }.sentence(&verb, ProgressStatus::Running);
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
            kind: ToastKind::Progress { verb, done: 0, total, unit, status: ProgressStatus::Running, control },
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
                        toast.phase =
                            Phase::Visible { lifetime: Lifetime::Timed { remaining_ms: 1000, generation: 1 }, holds };
                        if self.focused && !toast.expanded() {
                            effects.push(Effect::ArmExpiry { id, generation: 1, after_ms: 1000 });
                        }
                    }
                }
            }
        }
        let sentence = self.toasts.get(index).and_then(|toast| match &toast.kind {
            ToastKind::Progress { verb, done, total, unit, status, .. } => {
                Some(ProgressSnapshot { done: *done, total: *total, unit: *unit }.sentence(verb, *status))
            }
            ToastKind::Plain => None,
        });
        if let Some(sentence) = sentence {
            let body = self.body(&sentence, 6, measure);
            if let Some(toast) = self.toasts.get_mut(index) {
                toast.message = sentence;
                toast.body = body;
            }
        }
        effects.push(self.bump());
        effects
    }

    fn start_fade(&mut self, index: usize) -> Vec<Effect> {
        let Some(toast) = self.toasts.get_mut(index) else {
            return Vec::new();
        };
        let id = toast.id;
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        toast.phase = Phase::Fading { token };
        vec![
            Effect::CancelExpiry(id),
            Effect::CancelCollapse(id),
            Effect::Fade { id, token, animated: self.animation },
            self.bump(),
        ]
    }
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

/// A simple ASCII and wide-character measure for model-only tests.
#[must_use]
pub fn plain_width(text: &str) -> u32 {
    text.chars().map(|character| u32::from(u8::from(is_wide(character)) + 1)).sum()
}

fn is_wide(character: char) -> bool {
    matches!(u32::from(character), 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6)
}
#[cfg(test)]
mod tests {
    use super::{
        Effect, HoldReason, Level, Lifetime, Phase, ProgressControl, ProgressEvent, ProgressOutcome, ProgressStart,
        ProgressStatus, ProgressUnit, Toast, ToastDraft, ToastId, ToastKind, ToastModel,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Debug)]
    struct FakeControl {
        paused: AtomicBool,
        cancelled: AtomicBool,
    }

    impl FakeControl {
        fn new() -> Arc<Self> {
            Arc::new(Self { paused: AtomicBool::new(false), cancelled: AtomicBool::new(false) })
        }
    }

    impl ProgressControl for FakeControl {
        fn pause(&self) {
            self.paused.store(true, Ordering::Release);
        }
        fn resume(&self) {
            self.paused.store(false, Ordering::Release);
        }
        fn cancel(&self) {
            self.cancelled.store(true, Ordering::Release);
        }
        fn paused(&self) -> bool {
            self.paused.load(Ordering::Acquire)
        }
    }

    fn width(text: &str) -> u32 {
        super::plain_width(text)
    }

    fn start_progress(
        model: &mut ToastModel,
        unit: ProgressUnit,
        total: Option<u64>,
        control: Arc<dyn ProgressControl>,
    ) -> (ToastId, Vec<Effect>) {
        model.progress_started(ProgressStart {
            verb: "Copying".to_owned(),
            unit,
            total,
            control,
            width: 80,
            height: 24,
            measure: &width,
        })
    }

    fn push(model: &mut ToastModel, title: &str, message: &str) -> ToastId {
        model.push(ToastDraft::new(Level::Info, title, message), 80, 24, &width);
        model.newest_visible().expect("a toast is visible")
    }

    #[test]
    fn pushes_keep_stack_order_and_the_oldest_non_sticky_leaves_first() {
        let mut model = ToastModel::default();
        let first = push(&mut model, "one", "first");
        let _sticky_effects = model.push(ToastDraft::new(Level::Error, "sticky", "keep").sticky(), 80, 24, &width);
        let sticky = model.newest_visible().expect("the sticky toast is visible");
        let second = push(&mut model, "two", "second");
        let third = push(&mut model, "three", "third");
        let fourth = push(&mut model, "four", "fourth");
        let fifth = push(&mut model, "five", "fifth");
        assert_eq!(model.toasts().len(), 4);
        assert!(model.toasts().iter().any(|toast| toast.id() == fifth));
        assert_eq!(model.overflow(), 2);
        assert!(!model.toasts().iter().any(|toast| toast.id() == first), "the oldest timed toast leaves first");
        assert!(!model.toasts().iter().any(|toast| toast.id() == second), "the next oldest leaves next");
        let sixth = push(&mut model, "six", "sixth");
        assert_eq!(model.overflow(), 3);
        assert_eq!(model.toasts().len(), 4);
        assert!(!model.toasts().iter().any(|toast| toast.id() == third), "a newer timed toast stays longer");
        assert!(model.toasts().iter().any(|toast| toast.id() == fourth), "a newer timed toast stays");
        assert!(model.toasts().iter().any(|toast| toast.id() == sixth));
        assert!(model.toasts().iter().any(|toast| toast.id() == sticky));
        assert_eq!(model.toasts().last().map(Toast::id), Some(sixth));
    }

    #[test]
    fn a_newer_info_toast_leaves_before_an_older_error() {
        let mut model = ToastModel::default();
        let error = {
            model.push(ToastDraft::new(Level::Error, "error", "keep"), 80, 24, &width);
            model.newest_visible().expect("an error toast is visible")
        };
        let first_info = push(&mut model, "info", "drop");
        let _third = push(&mut model, "third", "drop");
        let fourth = push(&mut model, "fourth", "drop");
        let fifth = push(&mut model, "fifth", "drop");
        let sixth = push(&mut model, "sixth", "drop");
        assert!(model.toasts().iter().any(|toast| toast.id() == error), "the error survives");
        assert!(!model.toasts().iter().any(|toast| toast.id() == first_info), "the oldest info left first");
        assert!(model.toasts().iter().any(|toast| toast.id() == fourth));
        assert!(model.toasts().iter().any(|toast| toast.id() == fifth));
        assert!(model.toasts().iter().any(|toast| toast.id() == sixth));
    }

    #[test]
    fn starting_progress_respects_the_cap() {
        let mut model = ToastModel::default();
        for index in 0..6 {
            model.push(ToastDraft::new(Level::Info, format!("a{index}"), "a"), 80, 24, &width);
        }
        let control = FakeControl::new();
        let (id, effects) = start_progress(&mut model, ProgressUnit::Members, Some(2), control);
        assert_eq!(model.toasts().len(), model.cap());
        assert!(model.toasts().iter().any(|toast| toast.id() == id));
        assert!(model.overflow() > 0);
        assert!(effects.iter().any(|effect| matches!(effect, Effect::OverflowChanged)));
    }

    #[test]
    fn fading_toasts_do_not_count_against_the_cap() {
        let mut model = ToastModel::default();
        for index in 0..3 {
            let id = push(&mut model, &format!("a{index}"), "a");
            let _ = model.dismiss(id);
        }
        assert_eq!(model.toasts().len(), 3, "the fading toasts are still held for the view");
        for index in 0..4 {
            push(&mut model, &format!("b{index}"), "b");
        }
        assert_eq!(model.toasts().iter().filter(|toast| toast.visible()).count(), 4);
        assert_eq!(model.overflow(), 0, "a fading toast never costs a visible one its slot");
    }

    #[test]
    fn a_sticky_toast_is_evicted_only_when_every_toast_is_sticky() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::new(Level::Info, "a", "a").sticky(), 80, 24, &width);
        model.push(ToastDraft::new(Level::Info, "b", "b").sticky(), 80, 24, &width);
        for index in 0..4 {
            model.push(ToastDraft::new(Level::Info, format!("s{index}"), "s").sticky(), 80, 24, &width);
        }
        assert_eq!(model.toasts().len(), 4);
        assert_eq!(model.overflow(), 2);
        assert_eq!(model.toasts()[0].title(), "s0", "the oldest sticky toast left");
    }

    #[test]
    fn the_cap_follows_a_short_viewport() {
        let mut model = ToastModel::default();
        for index in 0..4 {
            model.push(ToastDraft::new(Level::Info, format!("a{index}"), "a"), 80, 4, &width);
        }
        assert_eq!(model.toasts().len(), 1, "height 4 leaves one toast slot");
        assert_eq!(model.overflow(), 3);
    }

    #[test]
    fn an_identical_message_coalesces() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "Copy failed", "EACCES");
        push(&mut model, "Copy failed", "EACCES");
        assert_eq!(model.toasts().len(), 1);
        assert_eq!(model.toasts()[0].id(), id);
        assert_eq!(model.toasts()[0].count(), 2);
    }

    #[test]
    fn coalescing_rearms_the_clock_and_retires_the_old_generation() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "Copy failed", "EACCES");
        let effects = model.push(ToastDraft::new(Level::Info, "Copy failed", "EACCES"), 80, 24, &width);
        let generation = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::ArmExpiry { generation, after_ms, .. } => {
                    assert_eq!(*after_ms, 3000);
                    Some(*generation)
                }
                _ => None,
            })
            .expect("the coalesced toast rearmed");
        assert!(model.expire(id, generation - 1).is_empty(), "the retired timer cannot expire it");
        assert!(model.expire(id, generation).iter().any(|effect| matches!(effect, Effect::Fade { .. })));
    }

    #[test]
    fn coalescing_an_expanded_toast_rearms_its_collapse() {
        let mut model = ToastModel::default();
        let _ = model.push(ToastDraft::new(Level::Info, "Copy failed", "word ".repeat(80)), 80, 24, &width);
        let id = model.toasts()[0].id();
        let first = model
            .toggle_expand(id)
            .into_iter()
            .find_map(|effect| match effect {
                Effect::ArmCollapse { generation, .. } => Some(generation),
                _ => None,
            })
            .expect("the first expansion arms a collapse");
        let effects = model.push(ToastDraft::new(Level::Info, "Copy failed", "word ".repeat(80)), 80, 24, &width);
        let second = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::ArmCollapse { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("coalescing rearmed the collapse");
        assert!(second > first, "the old collapse generation is retired");
        assert!(model.collapse(id, Some(first)).is_empty(), "the old timer cannot fold it");
        assert!(!model.collapse(id, Some(second)).is_empty(), "the new timer folds it");
    }

    #[test]
    fn duration_defaults_and_sticky_has_no_clock() {
        let mut model = ToastModel::default();
        let effect = model.push(ToastDraft::new(Level::Info, "a", "a"), 80, 24, &width);
        assert!(matches!(effect.as_slice(), [Effect::ArmExpiry { after_ms: 3000, .. }, ..]));
        model.set_duration(1500);
        let effect = model.push(ToastDraft::new(Level::Info, "b", "b"), 80, 24, &width);
        assert!(matches!(effect.as_slice(), [Effect::ArmExpiry { after_ms: 1500, .. }, ..]));
        let effect = model.push(ToastDraft::new(Level::Info, "c", "c").sticky(), 80, 24, &width);
        assert!(!effect.iter().any(|effect| matches!(effect, Effect::ArmExpiry { .. })));
        assert!(matches!(model.toasts()[2].phase(), Phase::Visible { lifetime: Lifetime::Sticky, .. }));
    }

    #[test]
    fn a_toast_pushed_while_unfocused_starts_held() {
        let mut model = ToastModel::default();
        model.set_focused(false);
        let effects = model.push(ToastDraft::new(Level::Info, "a", "a"), 80, 24, &width);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::ArmExpiry { .. })), "no clock while unfocused");
        assert!(matches!(
            model.toasts()[0].phase(),
            Phase::Visible { holds, .. } if holds.contains(&HoldReason::Unfocused)
        ));
    }

    #[test]
    fn a_hold_freezes_and_release_resumes_the_exact_remainder() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "a", "a");
        let hold = model.hold(id, HoldReason::Pointer, 1234);
        assert!(hold.iter().any(|effect| matches!(effect, Effect::CancelExpiry(_))));
        assert_eq!(model.remaining_ms(id), Some(1234));
        let release = model.release(id, HoldReason::Pointer);
        assert!(release.iter().any(|effect| matches!(effect, Effect::ArmExpiry { after_ms: 1234, .. })));
    }

    #[test]
    fn unfocus_holds_every_toast_and_focus_resumes_it() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "a", "a");
        model.focus_changed(false, &|_| 1234);
        assert!(
            matches!(
                model.toasts()[0].phase(),
                Phase::Visible { holds, .. } if holds.contains(&HoldReason::Unfocused)
            ),
            "the unfocused hold is present"
        );
        let remaining = model.remaining_ms(id).expect("the timer is frozen");
        assert_eq!(remaining, 1234, "the real remainder is frozen, not the full duration");
        model.expire(id, 1);
        assert!(matches!(model.toasts()[0].phase(), Phase::Visible { .. }));
        let resume = model.focus_changed(true, &|_| 1234);
        assert!(matches!(model.toasts()[0].phase(), Phase::Visible { holds, .. } if holds.is_empty()));
        assert!(
            resume.iter().any(|effect| matches!(effect, Effect::ArmExpiry { after_ms, .. } if *after_ms == remaining))
        );
    }

    #[test]
    fn expanding_holds_and_the_collapse_timeout_folds_it_back() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "long", &"word ".repeat(80));
        assert!(model.toasts()[0].body().can_expand());
        let expand = model.toggle_expand(id);
        assert!(expand.iter().any(|effect| matches!(effect, Effect::ArmCollapse { after_ms: 30_000, .. })));
        assert!(model.toasts()[0].expanded());
        let generation = expand
            .iter()
            .find_map(|effect| match effect {
                Effect::ArmCollapse { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("the collapse armed with a generation");
        let collapse = model.collapse(id, Some(generation));
        assert!(collapse.iter().any(|effect| matches!(effect, Effect::CancelCollapse(_))));
        assert!(!model.toasts()[0].expanded());
        let expand = model.toggle_expand(id);
        assert!(expand.iter().any(|effect| matches!(effect, Effect::ArmCollapse { .. })));
        let collapse = model.toggle_expand(id);
        assert!(collapse.iter().any(|effect| matches!(effect, Effect::CancelCollapse(_))));
        assert!(!model.toasts()[0].expanded());
    }

    #[test]
    fn a_sticky_toast_still_folds_on_its_collapse_timer() {
        let mut model = ToastModel::default();
        let _ = model.push(ToastDraft::new(Level::Error, "sticky", "word ".repeat(80)).sticky(), 80, 24, &width);
        let id = model.toasts()[0].id();
        let expand = model.toggle_expand(id);
        let generation = expand
            .iter()
            .find_map(|effect| match effect {
                Effect::ArmCollapse { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("a sticky expansion still arms a collapse");
        let collapse = model.collapse(id, Some(generation));
        assert!(collapse.iter().any(|effect| matches!(effect, Effect::CancelCollapse(_))));
        assert!(!model.toasts()[0].expanded(), "the sticky toast folds back");
        assert!(
            !collapse.iter().any(|effect| matches!(effect, Effect::ArmExpiry { .. })),
            "a folded sticky toast has no expiry clock"
        );
    }

    #[test]
    fn a_fitting_toast_never_expands() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "short", "fits");
        assert!(!model.toasts()[0].body().can_expand());
        assert_eq!(model.toggle_expand(id), Vec::new());
    }

    #[test]
    fn narrow_widths_clamp_inside_the_viewport_and_wrap_hard_paths() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::new(Level::Info, "a", "/a/very/long/path/without/spaces"), 10, 24, &width);
        assert_eq!(model.card_width(), 10);
        assert!(model.card_width() <= 10);
        assert_eq!(model.text_budget(), 8, "a hidden icon column gives its cells back to the text");
        let lines = model.toasts()[0].body().lines(false, model.text_budget(), &width);
        assert!(lines.len() <= ToastModel::COMPACT_ROWS);
        assert!(lines[lines.len() - 1].ends_with('…'));
        assert!(lines.iter().all(|line| width(line) <= 9), "the ellipsis stays inside the budget");
        assert_eq!(model.right_inset(), 0);
        model.relayout(80, 24, &width);
        assert_eq!(model.card_width(), 32);
        assert_eq!(model.right_inset(), 2);

        let mut icons = ToastModel::default();
        icons.set_show_icons(true);
        icons.push(ToastDraft::new(Level::Info, "a", "/a/very/long/path/without/spaces"), 10, 24, &width);
        assert_eq!(icons.text_budget(), 5, "the icon column and its gap take three cells");
    }

    #[test]
    fn an_outline_border_takes_text_columns_and_card_rows() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::new(Level::Info, "a", "one two three"), 80, 24, &width);
        let solid_budget = model.text_budget();
        let solid_height = model.card_height(&model.toasts()[0]);
        let effects = model.set_border(2, &width);
        assert!(effects.iter().any(|effect| matches!(effect, Effect::Sync)));
        assert_eq!(model.text_budget(), solid_budget.saturating_sub(2), "the border takes two columns");
        assert_eq!(model.card_height(&model.toasts()[0]), solid_height.saturating_add(2), "the border takes two rows");
    }

    #[test]
    fn an_outline_border_lowers_the_toast_cap() {
        let mut model = ToastModel::default();
        let _ = model.set_border(2, &width);
        for index in 0..3 {
            model.push(ToastDraft::new(Level::Info, format!("a{index}"), "a"), 80, 10, &width);
        }
        assert_eq!(model.toasts().len(), 1, "a bordered card fits one slot");
        assert_eq!(model.overflow(), 2);
    }

    #[test]
    fn a_wide_character_costs_two_cells() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::new(Level::Info, "a", "日本語日本語"), 20, 24, &width);
        let budget = model.text_budget();
        let lines = model.toasts()[0].body().lines(false, budget, &width);
        assert!(lines.iter().all(|line| width(line) <= u32::try_from(budget).unwrap_or(u32::MAX)));
    }

    #[test]
    fn a_cut_wide_line_puts_the_ellipsis_inside_the_budget() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::new(Level::Info, "a", "日本語".repeat(20)), 20, 24, &width);
        let lines = model.toasts()[0].body().lines(false, model.text_budget(), &width);
        let last = lines.last().expect("a cut line exists");
        assert!(last.ends_with('…'));
        assert!(width(last) <= 18, "the ellipsis stays inside the measured budget");
    }

    #[test]
    fn stale_expiry_and_fade_tokens_are_ignored() {
        let mut model = ToastModel::default();
        let id = push(&mut model, "a", "a");
        assert!(model.expire(id, 99).is_empty(), "a stale expiry does nothing");
        let dismiss = model.dismiss(id);
        let Some(Effect::Fade { token, .. }) = dismiss.iter().find(|effect| matches!(effect, Effect::Fade { .. }))
        else {
            panic!("a fade effect was emitted");
        };
        let token = *token;
        assert_eq!(model.fade_finished(id, token + 1), Vec::new());
        model.fade_finished(id, token);
        assert!(model.toasts().is_empty());
    }

    #[test]
    fn clear_removes_every_toast_and_timer_slot() {
        let mut model = ToastModel::default();
        push(&mut model, "a", "a");
        model.push(ToastDraft::new(Level::Error, "b", "b").sticky(), 80, 24, &width);
        let effects = model.clear();
        assert!(model.toasts().is_empty());
        assert_eq!(model.overflow(), 0);
        assert_eq!(effects.iter().filter(|effect| matches!(effect, Effect::CancelExpiry(_))).count(), 2);
        assert!(effects.iter().any(|effect| matches!(effect, Effect::Removed(_))));
        assert!(!model.is_visible());
    }

    #[test]
    fn a_shorter_relayout_evicts_to_the_new_cap() {
        let mut model = ToastModel::default();
        for index in 0..3 {
            model.push(ToastDraft::new(Level::Info, format!("a{index}"), "a"), 80, 40, &width);
        }
        assert_eq!(model.toasts().len(), 3);
        let effects = model.relayout(80, 6, &width);
        assert!(model.toasts().len() <= 1, "the shorter viewport keeps at most one card");
        assert!(model.overflow() >= 2, "the evicted toasts join the overflow row");
        assert!(effects.iter().any(|effect| matches!(effect, Effect::OverflowChanged)));
        assert!(effects.iter().any(|effect| matches!(effect, Effect::Removed(_))));
    }

    #[test]
    fn overflow_resets_when_the_stack_empties() {
        let mut model = ToastModel::default();
        for index in 0..6 {
            model.push(ToastDraft::new(Level::Info, format!("a{index}"), "a"), 80, 4, &width);
        }
        assert!(model.overflow() > 0);
        model.dismiss_all();
        let fading: Vec<(ToastId, u64)> = model
            .toasts()
            .iter()
            .filter_map(|toast| match toast.phase() {
                Phase::Fading { token } => Some((toast.id(), *token)),
                Phase::Visible { .. } => None,
            })
            .collect();
        for (id, token) in fading {
            model.fade_finished(id, token);
        }
        assert_eq!(model.overflow(), 0);
    }

    #[test]
    fn progress_is_sticky_then_settles_and_fades() {
        let mut model = ToastModel::default();
        let control = FakeControl::new();
        let concrete = Arc::clone(&control);
        let control: Arc<dyn ProgressControl> = concrete;
        let (id, effects) = start_progress(&mut model, ProgressUnit::Bytes, Some(100), control);
        assert!(matches!(model.toasts()[0].kind(), ToastKind::Progress { .. }));
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::ArmExpiry { .. })));
        model.progress(id, ProgressEvent::Counted { done: 25, total: Some(100) }, &width);
        if let ToastKind::Progress { done, .. } = model.toasts()[0].kind() {
            assert_eq!(*done, 25);
        }
        model.progress(id, ProgressEvent::Paused, &width);
        if let ToastKind::Progress { status, .. } = model.toasts()[0].kind() {
            assert_eq!(*status, ProgressStatus::Paused);
        }
        let settle = model.progress(id, ProgressEvent::Settled(ProgressOutcome::Done), &width);
        assert!(settle.iter().any(|effect| matches!(effect, Effect::ArmExpiry { after_ms: 1000, .. })));
        if let ToastKind::Progress { status, .. } = model.toasts()[0].kind() {
            assert_eq!(*status, ProgressStatus::Done);
        }
        let fade = model.expire(id, 1);
        assert!(fade.iter().any(|effect| matches!(effect, Effect::Fade { .. })));
    }

    #[test]
    fn a_failed_progress_stays_sticky() {
        let mut model = ToastModel::default();
        let control = FakeControl::new();
        let (id, _) = start_progress(&mut model, ProgressUnit::Members, None, control);
        let effects = model.progress(id, ProgressEvent::Settled(ProgressOutcome::Failed), &width);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::ArmExpiry { .. })));
        if let ToastKind::Progress { status, .. } = model.toasts()[0].kind() {
            assert_eq!(*status, ProgressStatus::Failed);
        }
    }

    #[test]
    fn a_sentence_draft_has_no_title() {
        let draft = ToastDraft::sentence(Level::Error, "Couldn't open a.txt: Permission denied.");
        assert_eq!(draft.title, "");
        assert_eq!(draft.message, "Couldn't open a.txt: Permission denied.");
    }

    #[test]
    fn a_one_line_sentence_card_is_body_plus_two() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::sentence(Level::Info, "Copied 3 items."), 80, 24, &width);
        assert_eq!(model.toasts()[0].body().compact_rows(), 1);
        assert_eq!(model.card_height(&model.toasts()[0]), 3, "one body row plus two padding rows");
        let _ = model.set_border(2, &width);
        assert_eq!(model.card_height(&model.toasts()[0]), 5, "the border adds two rows");
    }

    #[test]
    fn a_one_line_progress_card_is_seven_rows() {
        let mut model = ToastModel::default();
        let control: Arc<dyn ProgressControl> = FakeControl::new();
        let _ = start_progress(&mut model, ProgressUnit::Members, Some(5), control);
        let toast = &model.toasts()[0];
        assert_eq!(toast.body().compact_rows(), 1);
        assert_eq!(model.card_height(toast), 7, "one body row, the bar, the controls, both blanks, and padding");
        let _ = model.set_border(2, &width);
        assert_eq!(model.card_height(&model.toasts()[0]), 9);
    }

    #[test]
    fn a_progress_event_rewraps_the_sentence() {
        let mut model = ToastModel::default();
        let control: Arc<dyn ProgressControl> = FakeControl::new();
        let (id, _) = start_progress(&mut model, ProgressUnit::Members, Some(5), control);
        model.progress(id, ProgressEvent::Counted { done: 2, total: Some(5) }, &width);
        assert_eq!(model.toasts()[0].message(), "Copying 2 of 5 items.");
        model.progress(id, ProgressEvent::Paused, &width);
        assert_eq!(model.toasts()[0].message(), "Copying 2 of 5 items, paused.");
        model.progress(id, ProgressEvent::Settled(ProgressOutcome::Done), &width);
        assert_eq!(model.toasts()[0].message(), "Copied 2 items.");
    }

    #[test]
    fn a_coalesced_sentence_renders_the_count_in_front() {
        let mut model = ToastModel::default();
        model.push(ToastDraft::sentence(Level::Error, "Couldn't open a.txt: Permission denied."), 80, 24, &width);
        model.push(ToastDraft::sentence(Level::Error, "Couldn't open a.txt: Permission denied."), 80, 24, &width);
        assert_eq!(model.toasts()[0].count(), 2);
        let lines = model.toasts()[0].body().lines(false, model.text_budget(), &width);
        assert!(lines[0].starts_with("×2 Couldn't open"), "{lines:?}");
    }

    #[test]
    fn every_position_anchors_on_its_side() {
        use crate::config::notification::ToastPosition;
        let mut model = ToastModel::default();
        model.set_position(ToastPosition::TopRight);
        assert_eq!(model.right_inset(), 2);
        assert_eq!(model.left_inset(), model.width - model.card_width() - 2);
        model.set_position(ToastPosition::TopLeft);
        assert_eq!(model.left_inset(), 2);
        assert_eq!(model.right_inset(), model.width - model.card_width() - 2);
        model.set_position(ToastPosition::BottomRight);
        assert!(model.position().is_bottom());
        assert_eq!(model.right_inset(), 2, "a bottom corner keeps the same horizontal anchor");
    }

    #[test]
    fn a_tall_progress_card_lowers_the_visible_cap() {
        let mut model = ToastModel::default();
        for index in 0..3 {
            model.push(ToastDraft::new(Level::Info, format!("a{index}"), "a"), 80, 24, &width);
        }
        let before = model.cap();
        let control: Arc<dyn ProgressControl> = FakeControl::new();
        let _ = start_progress(&mut model, ProgressUnit::Members, Some(5), control);
        assert!(model.cap() < before, "the progress card is taller than a plain one");
        assert!(model.toasts().len() <= model.cap(), "the stack never exceeds the new cap");
    }
}
