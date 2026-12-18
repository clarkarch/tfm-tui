//! One option palette for every dialog option and action button.
//!
//! ## States
//!
//! [`OptionState`] is `Selected`, `Resting`, or `Disabled`. The mapping below
//! is the only place a state becomes a color, a dim attribute, or a pointer.
//!
//! ## Invariants
//!
//! - A selected option is `text_base` on `surface_selected`.
//! - A resting option is muted on the panel surface.
//! - A disabled option is muted, dim, and not clickable.
//! - An action button shares those colors but never paints a background box:
//!   a lit action is `text_base` on the dialog surface, not a filled chip.

use crate::theme::ResolvedTheme;
use opentui::prelude::{Color as OpenColor, MousePointer};

/// One option's visual state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionState {
    /// The cursor is here.
    Selected,
    /// Available but not focused.
    Resting,
    /// Unavailable.
    Disabled,
}

/// One option's resolved paint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OptionPaint {
    /// The text color.
    pub foreground: OpenColor,
    /// The surface.
    pub background: OpenColor,
    /// Whether the option is dimmed.
    pub dim: bool,
    /// The pointer shape.
    pub pointer: MousePointer,
}

/// Maps one option state to its palette.
pub(crate) fn paint(state: OptionState, resolved: &ResolvedTheme, surface: OpenColor) -> OptionPaint {
    let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
    let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
    let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
    match state {
        OptionState::Selected => {
            OptionPaint { foreground: base, background: selected, dim: false, pointer: MousePointer::POINTER }
        }
        OptionState::Resting => {
            OptionPaint { foreground: muted, background: surface, dim: false, pointer: MousePointer::POINTER }
        }
        OptionState::Disabled => {
            OptionPaint { foreground: muted, background: surface, dim: true, pointer: MousePointer::DEFAULT }
        }
    }
}

/// Maps one option state to the action-button palette.
///
/// Action buttons reuse [`paint`]'s colors, dim flag, and pointer, but keep
/// `surface` as their background: a selected or hovered action is lit text, not
/// a filled box, so the dialog surface stays visible under every label.
pub(crate) fn paint_action(state: OptionState, resolved: &ResolvedTheme, surface: OpenColor) -> OptionPaint {
    OptionPaint { background: surface, ..paint(state, resolved, surface) }
}

#[cfg(test)]
mod tests {
    use super::{OptionState, paint, paint_action};
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings};
    use opentui::prelude::{Color as OpenColor, MousePointer};

    fn resolved() -> ResolvedTheme {
        *crate::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::default()).expect("theme").theme()
    }

    #[test]
    fn each_option_state_maps_to_the_documented_palette() {
        let theme = resolved();
        let surface = crate::shell::theme_adapter::to_open_color(theme.surface_raised);
        let selected = paint(OptionState::Selected, &theme, surface);
        assert_eq!(selected.foreground, crate::shell::theme_adapter::to_open_color(theme.text_base));
        assert_eq!(selected.background, crate::shell::theme_adapter::to_open_color(theme.surface_selected));
        assert!(!selected.dim);
        assert_eq!(selected.pointer, MousePointer::POINTER);

        let resting = paint(OptionState::Resting, &theme, surface);
        assert_eq!(resting.foreground, crate::shell::theme_adapter::to_open_color(theme.text_muted));
        assert_eq!(resting.background, surface);
        assert!(!resting.dim);
        assert_eq!(resting.pointer, MousePointer::POINTER);

        let disabled = paint(OptionState::Disabled, &theme, surface);
        assert_eq!(disabled.foreground, crate::shell::theme_adapter::to_open_color(theme.text_muted));
        assert_eq!(disabled.background, surface);
        assert!(disabled.dim);
        assert_eq!(disabled.pointer, MousePointer::DEFAULT);
        assert_ne!(disabled.background, OpenColor::TRANSPARENT, "a disabled option never looks clickable");
    }

    #[test]
    fn an_action_lights_its_text_and_never_paints_a_background_box() {
        let theme = resolved();
        let surface = crate::shell::theme_adapter::to_open_color(theme.surface_raised);
        let base = crate::shell::theme_adapter::to_open_color(theme.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(theme.text_muted);

        let lit = paint_action(OptionState::Selected, &theme, surface);
        assert_eq!(lit.foreground, base, "the cursor lights the action");
        assert_eq!(lit.background, surface, "the dialog surface stays under a lit action");
        assert!(!lit.dim);
        assert_eq!(lit.pointer, MousePointer::POINTER);

        let resting = paint_action(OptionState::Resting, &theme, surface);
        assert_eq!(resting.foreground, muted);
        assert_eq!(resting.background, surface);
        assert!(!resting.dim);

        let disabled = paint_action(OptionState::Disabled, &theme, surface);
        assert_eq!(disabled.foreground, muted);
        assert_eq!(disabled.background, surface);
        assert!(disabled.dim, "a disabled action is dim");
        assert_eq!(disabled.pointer, MousePointer::DEFAULT);
    }
}
