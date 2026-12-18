//! The progress control row: its actions and their shared paint.
//!
//! ## Invariants
//!
//! - The primary control ([`ProgressAction::Toggle`]) is lit while nothing is
//!   hovered, and the other control is muted.
//! - A hovered control is lit and the other is muted, so exactly one is lit.
//! - A disabled control is muted and dim, with the default pointer.
//! - Leaving a control returns it to its base state.
//! - Repainting keeps the hover, so a progress event cannot wipe it.

use crate::shell::option::{self, OptionState};
use crate::theme::ResolvedTheme;
use opentui::prelude::{Attributes, Color as OpenColor, Text, Widget};

/// A progress control label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgressAction {
    /// Toggle pause and resume.
    Toggle,
    /// Cancel the operation.
    Cancel,
}

/// The palette and pointer inputs one progress control row paints from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ControlVisual {
    hovered: Option<ProgressAction>,
    enabled: bool,
    resolved: ResolvedTheme,
    surface: OpenColor,
}

impl ControlVisual {
    /// The base state before any hover.
    pub(crate) fn new(resolved: ResolvedTheme, surface: OpenColor, enabled: bool) -> Self {
        Self { hovered: None, enabled, resolved, surface }
    }

    /// Whether the controls are live.
    pub(crate) const fn enabled(self) -> bool {
        self.enabled
    }

    /// The shared option state one control paints in.
    fn state(self, action: ProgressAction) -> OptionState {
        if !self.enabled {
            return OptionState::Disabled;
        }
        if self.hovered == Some(action) || (self.hovered.is_none() && action == ProgressAction::Toggle) {
            OptionState::Selected
        } else {
            OptionState::Resting
        }
    }

    /// The shared action paint for one control.
    fn paint(self, action: ProgressAction) -> option::OptionPaint {
        option::paint_action(self.state(action), &self.resolved, self.surface)
    }

    /// Record a pointer enter or leave on one control.
    pub(crate) fn with_hover(mut self, action: ProgressAction, hovered: bool) -> Self {
        if hovered {
            self.hovered = Some(action);
        } else if self.hovered == Some(action) {
            self.hovered = None;
        }
        self
    }

    /// The same hover state on a fresh palette.
    ///
    /// A control that is no longer live drops its hover, so a stale pointer
    /// cannot light it again when it comes back.
    pub(crate) fn repainted(self, resolved: ResolvedTheme, surface: OpenColor, enabled: bool) -> Self {
        let hovered = if enabled { self.hovered } else { None };
        Self { hovered, enabled, resolved, surface }
    }
}

/// Apply one control visual to both progress controls.
pub(crate) fn paint_controls(pause: &Text, cancel: &Text, visual: ControlVisual) {
    for (action, control) in [(ProgressAction::Toggle, pause), (ProgressAction::Cancel, cancel)] {
        let paint = visual.paint(action);
        control.fg(paint.foreground).bg(paint.background).mouse_pointer(paint.pointer);
        control.attributes(if paint.dim { Attributes::DIM } else { Attributes::NONE });
    }
}

#[cfg(test)]
mod tests {
    use super::{ControlVisual, ProgressAction};
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings};
    use opentui::prelude::MousePointer;

    fn resolved() -> ResolvedTheme {
        let resolution = crate::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::new())
            .expect("the default theme resolves");
        *resolution.theme()
    }

    fn controls(resolved: ResolvedTheme) -> ControlVisual {
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        ControlVisual::new(resolved, surface, true)
    }

    #[test]
    fn the_primary_control_is_lit_and_cancel_is_muted_without_a_background_box() {
        let resolved = resolved();
        let visual = controls(resolved);
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let primary = visual.paint(ProgressAction::Toggle);
        let cancel = visual.paint(ProgressAction::Cancel);
        assert_eq!(primary.foreground, crate::shell::theme_adapter::to_open_color(resolved.text_base));
        assert_eq!(primary.background, surface, "a lit control paints no background box");
        assert!(!primary.dim);
        assert_eq!(primary.pointer, MousePointer::POINTER);
        assert_eq!(cancel.foreground, crate::shell::theme_adapter::to_open_color(resolved.text_muted));
        assert_eq!(cancel.background, surface);
        assert!(!cancel.dim);
        assert_eq!(cancel.pointer, MousePointer::POINTER);
        assert_ne!(primary.foreground, cancel.foreground, "exactly one control is lit");
    }

    #[test]
    fn hovering_swaps_the_lit_control_and_leaving_restores_it() {
        let resolved = resolved();
        let base = controls(resolved);
        let lit = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);

        let hovered = base.with_hover(ProgressAction::Cancel, true);
        assert_eq!(hovered.paint(ProgressAction::Cancel).foreground, lit);
        assert_eq!(hovered.paint(ProgressAction::Toggle).foreground, muted);

        let left = hovered.with_hover(ProgressAction::Cancel, false);
        assert_eq!(left.paint(ProgressAction::Toggle).foreground, lit);
        assert_eq!(left.paint(ProgressAction::Cancel).foreground, muted);
    }

    #[test]
    fn a_follow_up_sync_keeps_the_hovered_paint() {
        let resolved = resolved();
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let hovered = controls(resolved).with_hover(ProgressAction::Cancel, true);
        let repainted = hovered.repainted(resolved, surface, true);
        assert_eq!(repainted, hovered, "a repaint carries the hover forward");
        let lit = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        assert_eq!(repainted.paint(ProgressAction::Cancel).foreground, lit);
        assert_eq!(repainted.paint(ProgressAction::Toggle).foreground, muted);
    }

    #[test]
    fn a_disabled_control_is_dim_and_not_clickable() {
        let resolved = resolved();
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let visual = ControlVisual::new(resolved, surface, false);
        for action in [ProgressAction::Toggle, ProgressAction::Cancel] {
            let paint = visual.paint(action);
            assert!(paint.dim, "{action:?} is dim while disabled");
            assert_eq!(paint.foreground, crate::shell::theme_adapter::to_open_color(resolved.text_muted));
            assert_eq!(paint.pointer, MousePointer::DEFAULT);
        }
    }
}
