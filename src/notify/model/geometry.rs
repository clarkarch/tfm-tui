//! The toast stack's pure geometry.
//!
//! Width, insets, padding, text budget, and card height derive from the
//! viewport and the current border chrome. The Outline border sits inside the
//! card width and adds to the card height, so the model re-wraps and re-caps
//! when the interface style changes.

use super::{Toast, ToastKind, ToastModel, body_rows};

impl ToastModel {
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

    /// The right inset for the current viewport.
    #[must_use]
    pub fn right_inset(&self) -> u16 {
        let width = self.card_width();
        self.width.saturating_sub(width).min(2)
    }

    /// The card's left cell.
    #[must_use]
    pub fn left_inset(&self) -> u16 {
        self.width.saturating_sub(self.card_width()).saturating_sub(self.right_inset())
    }

    /// The horizontal padding one card uses.
    #[must_use]
    pub fn card_padding(&self) -> u16 {
        u16::from(self.card_width() > 2)
    }

    /// The text budget inside a card.
    ///
    /// An Outline border sits inside the card width, so it takes its cells
    /// from the text budget.
    #[must_use]
    pub fn text_budget(&self) -> usize {
        usize::from(
            self.card_width()
                .saturating_sub(self.card_padding() * 2)
                .saturating_sub(Self::ICON_WIDTH)
                .saturating_sub(Self::ICON_GAP)
                .saturating_sub(self.border),
        )
    }

    /// The card height for one toast, border included.
    #[must_use]
    pub fn card_height(&self, toast: &Toast) -> u16 {
        if matches!(toast.kind, ToastKind::Progress { .. }) {
            return 5u16.saturating_add(self.border);
        }
        let rows = body_rows(toast);
        u16::try_from(rows.saturating_add(3)).unwrap_or(u16::MAX).saturating_add(self.border)
    }
}
