//! The toast stack's pure geometry.
//!
//! Width, insets, padding, text budget, card height, and the visible cap
//! derive from the viewport, the current border chrome, and the presentation
//! settings. The Outline border sits inside the card width and adds to the
//! card height, so the model re-wraps and re-caps when the interface style
//! changes.
//!
//! ## Invariants
//!
//! - The horizontal inset comes from the anchored side.
//! - The text budget drops the icon column only while it is shown.
//! - A card is its body rows plus its fixed rows plus the border.
//! - The cap is computed from the tallest card in the stack plus the incoming
//!   card, so a progress card cannot push the stack past the viewport.
//! - Eviction counts only visible toasts and prefers the oldest non-sticky,
//!   non-error toast first.

use super::{Effect, Level, Lifetime, Phase, Toast, ToastBody, ToastKind, ToastModel};
use crate::text::{ellipsize, wrap};

impl ToastBody {
    /// The number of compact body rows.
    #[must_use]
    pub const fn compact_rows(&self) -> usize {
        self.compact_rows
    }

    /// The number of expanded body rows.
    #[must_use]
    pub const fn expanded_rows(&self) -> usize {
        self.expanded_rows
    }

    /// Whether the message is cut in the compact view.
    #[must_use]
    pub const fn can_expand(&self) -> bool {
        self.can_expand
    }

    /// The body lines for the requested presentation.
    #[must_use]
    pub fn lines(&self, expanded: bool, budget: usize, measure: &dyn Fn(&str) -> u32) -> Vec<String> {
        let kept = if expanded { self.expanded_rows } else { self.compact_rows };
        let mut lines: Vec<String> = self.full_lines.iter().take(kept).cloned().collect();
        if self.full_lines.len() > kept
            && let Some(last) = lines.last_mut()
        {
            *last = ellipsize(last, budget, measure);
        }
        lines
    }
}

impl Toast {
    /// The rows outside the body.
    ///
    /// A plain card spends one row on its title when it has one, plus one
    /// padding row above and below. A progress card hides the title but adds
    /// the bar, the controls, and one blank row around each.
    pub(super) fn fixed_rows(&self) -> u16 {
        match &self.kind {
            ToastKind::Progress { .. } => 6,
            ToastKind::Plain if self.title.is_empty() => 2,
            ToastKind::Plain => 3,
        }
    }

    /// The text the body wraps: the sentence, with a repeat count in front.
    pub(super) fn body_text(&self) -> String {
        if self.count > 1 && self.title.is_empty() {
            format!("×{} {}", self.count, self.message)
        } else {
            self.message.clone()
        }
    }
}

/// The body rows one toast currently shows.
pub(super) fn body_rows(toast: &Toast) -> usize {
    if toast.expanded() { toast.body.expanded_rows() } else { toast.body.compact_rows() }
}

impl ToastModel {
    /// Re-wrap every body after a width, border, or icon-column change.
    ///
    /// Bodies wrap before the cap is recomputed, so the eviction uses the new
    /// row counts rather than the geometry the viewport just replaced.
    pub(super) fn rewrap(&mut self, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        let mut bodies = Vec::with_capacity(self.toasts.len());
        for toast in &self.toasts {
            bodies.push(self.body(&toast.body_text(), toast.fixed_rows(), measure));
        }
        for (toast, body) in self.toasts.iter_mut().zip(bodies) {
            toast.body = body;
        }
        let mut effects = self.evict_over_capacity();
        effects.push(self.bump());
        effects
    }

    fn expanded_cap(&self, fixed_rows: u16) -> usize {
        let chrome = fixed_rows.saturating_add(self.border);
        let room = self.height / 2;
        let available = room.saturating_sub(chrome);
        usize::from(available.clamp(
            u16::try_from(Self::COMPACT_ROWS).unwrap_or(u16::MAX),
            u16::try_from(Self::EXPANDED_ROWS).unwrap_or(u16::MAX),
        ))
    }

    /// Wrap one body to the current text budget.
    pub(super) fn body(&self, message: &str, fixed_rows: u16, measure: &dyn Fn(&str) -> u32) -> ToastBody {
        let budget = self.text_budget();
        let wrapped = wrap(message, budget, measure);
        let expanded_cap = self.expanded_cap(fixed_rows);
        let compact_rows = wrapped.len().min(Self::COMPACT_ROWS);
        let expanded_rows = wrapped.len().min(expanded_cap.max(compact_rows));
        ToastBody { can_expand: wrapped.len() > compact_rows, compact_rows, expanded_rows, full_lines: wrapped }
    }

    /// The body rows currently shown for one toast.
    #[must_use]
    pub fn body_rows(&self, toast: &Toast) -> usize {
        body_rows(toast)
    }

    /// The card width for the current viewport.
    #[must_use]
    pub fn card_width(&self) -> u16 {
        let room = self.width.saturating_sub(4).clamp(12, 32);
        room.min(self.width.max(1))
    }

    /// The top inset for the current viewport.
    #[must_use]
    pub const fn top_inset(&self) -> u16 {
        if self.height > 1 { 1 } else { 0 }
    }

    /// The inset of the anchored horizontal side.
    fn side_inset(&self) -> u16 {
        self.width.saturating_sub(self.card_width()).min(2)
    }

    /// The horizontal slack beside the card.
    fn slack(&self) -> u16 {
        self.width.saturating_sub(self.card_width())
    }

    /// The right inset for the current viewport and corner.
    #[must_use]
    pub fn right_inset(&self) -> u16 {
        if self.position.is_left() { self.slack().saturating_sub(self.side_inset()) } else { self.side_inset() }
    }

    /// The left cell of the stack.
    #[must_use]
    pub fn left_inset(&self) -> u16 {
        if self.position.is_left() { self.side_inset() } else { self.slack().saturating_sub(self.side_inset()) }
    }

    /// The horizontal padding one card uses.
    #[must_use]
    pub fn card_padding(&self) -> u16 {
        u16::from(self.card_width() > 2)
    }

    /// The text budget inside a card.
    ///
    /// An Outline border sits inside the card width, so it takes its cells
    /// from the text budget. A hidden icon column gives its cells back.
    #[must_use]
    pub fn text_budget(&self) -> usize {
        let icons = if self.show_icons { Self::ICON_WIDTH + Self::ICON_GAP } else { 0 };
        usize::from(
            self.card_width().saturating_sub(self.card_padding() * 2).saturating_sub(icons).saturating_sub(self.border),
        )
    }

    /// The card height for one toast, border included.
    #[must_use]
    pub fn card_height(&self, toast: &Toast) -> u16 {
        let rows = body_rows(toast);
        u16::try_from(rows).unwrap_or(u16::MAX).saturating_add(toast.fixed_rows()).saturating_add(self.border)
    }

    /// The visible card count for a stack ending in a card of `incoming_rows`.
    pub(super) fn cap_with(&self, incoming_rows: u16) -> usize {
        // One row is always kept for the overflow line, and a gap follows
        // every card but the first.
        const GAP_ROWS: usize = 1;
        let tallest =
            self.toasts.iter().map(|toast| self.card_height(toast)).max().unwrap_or(0).max(incoming_rows).max(1);
        let available = usize::from(self.height.saturating_sub(1)).saturating_sub(usize::from(self.top_inset()));
        available
            .saturating_add(GAP_ROWS)
            .checked_div(usize::from(tallest) + GAP_ROWS)
            .unwrap_or(0)
            .clamp(1, Self::MAX_VISIBLE)
    }

    /// The visible card count for the current stack.
    #[cfg_attr(not(test), allow(dead_code, reason = "the cap is read through cap_with in production"))]
    pub(super) fn cap(&self) -> usize {
        self.cap_with(0)
    }

    /// Make room for one new toast.
    ///
    /// Only visible toasts count against the cap, so a fading one never costs
    /// another its slot. The oldest non-sticky, non-error toast leaves first,
    /// then the oldest non-sticky error, and only then a sticky toast. If every
    /// entry is sticky the oldest one still leaves so a new toast always fits.
    pub(super) fn evict_for_capacity(&mut self, incoming_rows: u16) -> Vec<Effect> {
        let mut effects = Vec::new();
        while self.toasts.iter().filter(|toast| toast.visible()).count() >= self.cap_with(incoming_rows) {
            if !self.evict_oldest(&mut effects) {
                break;
            }
        }
        effects
    }

    /// Shrink the stack to the current cap after body heights changed.
    pub(super) fn evict_over_capacity(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        while self.toasts.iter().filter(|toast| toast.visible()).count() > self.cap_with(0) {
            if !self.evict_oldest(&mut effects) {
                break;
            }
        }
        effects
    }

    /// Remove the highest-priority overflow toast and report it.
    fn evict_oldest(&mut self, effects: &mut Vec<Effect>) -> bool {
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
            return false;
        };
        let toast = self.toasts.remove(index);
        self.overflow = self.overflow.saturating_add(1);
        effects.push(Effect::CancelExpiry(toast.id));
        effects.push(Effect::CancelCollapse(toast.id));
        effects.push(Effect::Removed(toast.id));
        effects.push(Effect::OverflowChanged);
        true
    }
}
