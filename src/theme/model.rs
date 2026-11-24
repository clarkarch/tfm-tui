//! The resolved semantic theme model.

use super::color::Color;

/// The appearance of a resolved theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedMode {
    /// A palette authored for a dark terminal background.
    Dark,
    /// A palette authored for a light terminal background.
    Light,
}

impl ResolvedMode {
    /// The stable mode name used in settings and diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// A complete theme snapshot.
///
/// Every published snapshot has all semantic colors and all 16 ANSI colors.
/// The fields stay public so adapters can read one immutable value without
/// reaching into framework state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedTheme {
    /// The appearance selected by this snapshot.
    pub mode: ResolvedMode,
    /// Primary text.
    pub text_base: Color,
    /// Secondary text.
    pub text_muted: Color,
    /// De-emphasized text.
    pub text_faint: Color,
    /// Text on selected surfaces.
    pub text_selected: Color,
    /// Error text.
    pub text_danger: Color,
    /// Primary text in the sidebar.
    pub text_sidebar: Color,
    /// Secondary text in the sidebar.
    pub text_sidebar_muted: Color,
    /// The status bar's resting fill.
    pub status_background: Color,
    /// The status bar's primary text.
    pub status_foreground: Color,
    /// The status bar's secondary text.
    pub status_foreground_muted: Color,
    /// The main workspace background.
    pub surface_base: Color,
    /// Raised panels and sidebars.
    pub surface_raised: Color,
    /// Hover and transient controls.
    pub surface_high: Color,
    /// Selected rows and tiles.
    pub surface_selected: Color,
    /// Error surfaces.
    pub surface_danger: Color,
    /// Ordinary borders and dividers.
    pub border_normal: Color,
    /// Strong or focused borders.
    pub border_strong: Color,
    /// The primary interactive accent.
    pub accent: Color,
    /// Comment syntax.
    pub syntax_comment: Color,
    /// Keyword syntax.
    pub syntax_keyword: Color,
    /// Function syntax.
    pub syntax_function: Color,
    /// Variable syntax.
    pub syntax_variable: Color,
    /// Property syntax.
    pub syntax_property: Color,
    /// String syntax.
    pub syntax_string: Color,
    /// Number syntax.
    pub syntax_number: Color,
    /// Type syntax.
    pub syntax_type: Color,
    /// Operator syntax.
    pub syntax_operator: Color,
    /// Punctuation syntax.
    pub syntax_punctuation: Color,
    /// Error feedback.
    pub feedback_error: Color,
    /// Warning feedback.
    pub feedback_warning: Color,
    /// Success feedback.
    pub feedback_success: Color,
    /// Informational feedback.
    pub feedback_info: Color,
    /// Scrollbar tracks and thumbs.
    pub scrollbar: Color,
    /// The terminal's 16 ANSI colors, in ANSI index order.
    pub ansi: [Color; 16],
}

impl ResolvedTheme {
    /// Visit every color in a stable order.
    ///
    /// The order matches between two snapshots, so callers can pair old and
    /// new values when they need exact color-change events.
    pub fn colors(self) -> impl Iterator<Item = Color> {
        [
            self.text_base,
            self.text_muted,
            self.text_faint,
            self.text_selected,
            self.text_danger,
            self.text_sidebar,
            self.text_sidebar_muted,
            self.status_background,
            self.status_foreground,
            self.status_foreground_muted,
            self.surface_base,
            self.surface_raised,
            self.surface_high,
            self.surface_selected,
            self.surface_danger,
            self.border_normal,
            self.border_strong,
            self.accent,
            self.syntax_comment,
            self.syntax_keyword,
            self.syntax_function,
            self.syntax_variable,
            self.syntax_property,
            self.syntax_string,
            self.syntax_number,
            self.syntax_type,
            self.syntax_operator,
            self.syntax_punctuation,
            self.feedback_error,
            self.feedback_warning,
            self.feedback_success,
            self.feedback_info,
            self.scrollbar,
        ]
        .into_iter()
        .chain(self.ansi)
    }
}

#[cfg(test)]
mod tests {
    use super::ResolvedMode;

    #[test]
    fn mode_names_are_stable() {
        assert_eq!(ResolvedMode::Dark.as_str(), "dark");
        assert_eq!(ResolvedMode::Light.as_str(), "light");
    }
}
