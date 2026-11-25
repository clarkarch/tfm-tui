//! The debug overlay visibility and corner.
//!
//! ## States
//!
//! - `Hidden { corner }`: the framework overlay is off and the corner waits for
//!   the next show.
//! - `Visible { corner }`: the framework overlay is on in that corner.
//!
//! Both states carry the corner, so a stale corner combination is
//! unrepresentable.
//!
//! ## Transitions
//!
//! - `show` makes a hidden overlay visible.
//! - `hide` makes a visible overlay hidden.
//! - `toggle` is exactly one of show or hide and never changes the corner.
//! - `set_corner` changes the corner in either state.
//! - `apply` handles one overlay `ConfigChange`.
//!
//! Every transition returns the exact snapshot the runtime must write to the
//! App, so the effect cannot read a changed state later.
//!
//! ## Invariants
//!
//! - The variant alone decides the App overlay; there is no parallel bool.
//! - The corner is always one of the four values and survives a hide.
//! - This state is the only owner. The App is a mirror written by the runtime
//!   adapter.

use crate::config::OverlayCorner;
use crate::config::writer::ConfigChange;
use crate::shell::state::ShellEffect;

/// The overlay visibility and waiting corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayState {
    /// The overlay is off and remembers the corner for the next show.
    Hidden {
        /// The corner a later show reuses.
        corner: OverlayCorner,
    },
    /// The overlay is on in the carried corner.
    Visible {
        /// The shown corner.
        corner: OverlayCorner,
    },
}

impl Default for OverlayState {
    fn default() -> Self {
        Self::Hidden { corner: OverlayCorner::default() }
    }
}

impl OverlayState {
    /// Build the state from a saved toggle and corner.
    #[must_use]
    pub(crate) const fn new(enabled: bool, corner: OverlayCorner) -> Self {
        if enabled { Self::Visible { corner } } else { Self::Hidden { corner } }
    }

    /// The corner the overlay uses or reuses.
    pub(crate) const fn corner(self) -> OverlayCorner {
        match self {
            Self::Hidden { corner } | Self::Visible { corner } => corner,
        }
    }

    /// Whether the overlay is visible.
    pub(crate) const fn visible(self) -> bool {
        matches!(self, Self::Visible { .. })
    }

    /// Show the overlay, reusing the remembered corner.
    pub(crate) fn show(&mut self) -> ShellEffect {
        *self = Self::Visible { corner: self.corner() };
        self.effect()
    }

    /// Hide the overlay and keep the corner.
    pub(crate) fn hide(&mut self) -> ShellEffect {
        *self = Self::Hidden { corner: self.corner() };
        self.effect()
    }

    /// Flip the overlay without changing the corner.
    pub(crate) fn toggle(&mut self) -> ShellEffect {
        if self.visible() { self.hide() } else { self.show() }
    }

    /// Change the corner in either state.
    pub(crate) fn set_corner(&mut self, corner: OverlayCorner) -> ShellEffect {
        *self = if self.visible() { Self::Visible { corner } } else { Self::Hidden { corner } };
        self.effect()
    }

    /// Apply one overlay change, or answer `None` for any other change.
    pub(crate) fn apply(&mut self, change: &ConfigChange) -> Option<ShellEffect> {
        match change {
            ConfigChange::DebugOverlay(true) => Some(self.show()),
            ConfigChange::DebugOverlay(false) => Some(self.hide()),
            ConfigChange::DebugOverlayCorner(corner) => Some(self.set_corner(*corner)),
            _ => None,
        }
    }

    fn effect(self) -> ShellEffect {
        ShellEffect::DebugOverlay { visible: self.visible(), corner: self.corner() }
    }
}

impl OverlayCorner {
    /// The matching framework corner.
    pub(crate) const fn to_native(self) -> opentui::native::Corner {
        match self {
            Self::TopLeft => opentui::native::Corner::TopLeft,
            Self::TopRight => opentui::native::Corner::TopRight,
            Self::BottomLeft => opentui::native::Corner::BottomLeft,
            Self::BottomRight => opentui::native::Corner::BottomRight,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OverlayState;
    use crate::config::OverlayCorner;
    use crate::config::writer::ConfigChange;
    use crate::shell::state::ShellEffect;

    #[test]
    fn default_is_hidden_in_the_top_right() {
        let state = OverlayState::default();
        assert_eq!(state, OverlayState::Hidden { corner: OverlayCorner::TopRight });
        assert!(!state.visible());
    }

    #[test]
    fn toggle_flips_both_ways_and_keeps_the_corner() {
        let mut state = OverlayState::default();
        assert_eq!(state.toggle(), ShellEffect::DebugOverlay { visible: true, corner: OverlayCorner::TopRight });
        assert!(state.visible());

        state.set_corner(OverlayCorner::BottomLeft);
        assert_eq!(state.toggle(), ShellEffect::DebugOverlay { visible: false, corner: OverlayCorner::BottomLeft });
        assert!(!state.visible());

        let effect = state.show();
        assert_eq!(effect, ShellEffect::DebugOverlay { visible: true, corner: OverlayCorner::BottomLeft });
    }

    #[test]
    fn set_corner_works_in_both_states_and_apply_handles_both_changes() {
        let mut hidden = OverlayState::default();
        assert_eq!(
            hidden.apply(&ConfigChange::DebugOverlayCorner(OverlayCorner::TopLeft)),
            Some(ShellEffect::DebugOverlay { visible: false, corner: OverlayCorner::TopLeft })
        );
        assert_eq!(hidden, OverlayState::Hidden { corner: OverlayCorner::TopLeft });

        let mut visible = OverlayState::default();
        visible.apply(&ConfigChange::DebugOverlay(true));
        assert_eq!(
            visible.apply(&ConfigChange::DebugOverlayCorner(OverlayCorner::BottomRight)),
            Some(ShellEffect::DebugOverlay { visible: true, corner: OverlayCorner::BottomRight })
        );
        assert_eq!(visible, OverlayState::Visible { corner: OverlayCorner::BottomRight });
        assert_eq!(
            visible.apply(&ConfigChange::DebugOverlay(false)),
            Some(ShellEffect::DebugOverlay { visible: false, corner: OverlayCorner::BottomRight })
        );
        assert_eq!(visible.corner(), OverlayCorner::BottomRight, "the hide keeps the corner");
        assert_eq!(visible.apply(&ConfigChange::ThemeMode(crate::theme::ThemeMode::Light)), None);
    }
}
