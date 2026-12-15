//! One option palette for every dialog option.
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

#[cfg(test)]
mod tests {
    use super::{OptionState, paint};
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
}
