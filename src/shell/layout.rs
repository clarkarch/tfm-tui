//! Pure layout rules for the app shell.

/// The terminal size used by the shell layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShellViewport {
    /// The terminal width in cells.
    pub(crate) width: u16,
    /// The terminal height in cells.
    pub(crate) height: u16,
}

/// The width at which the sidebar appears.
const SIDEBAR_BREAKPOINT: u16 = 60;
/// The width at which the preview appears.
const PREVIEW_BREAKPOINT: u16 = 100;
/// The width of the sidebar when it is visible.
const SIDEBAR_WIDTH: u16 = 24;
/// The width of the preview when it is visible.
const PREVIEW_WIDTH: u16 = 32;
/// The largest terminal drawer height in cells.
const MAX_TERMINAL_HEIGHT: u16 = 12;
/// The optional notice row reserved outside the workspace.
const GLOBAL_CHROME_ROWS: u16 = 1;

/// Whether a region is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionVisibility {
    /// The region is hidden.
    Hidden,
    /// The region is visible.
    Visible,
}

/// The visible regions and sizes for one terminal size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShellLayout {
    sidebar: RegionVisibility,
    preview: RegionVisibility,
    sidebar_width: u16,
    preview_width: u16,
    terminal_height: u16,
}

impl ShellLayout {
    /// Derive the shell layout for a terminal size.
    #[must_use]
    pub(crate) fn calculate(viewport: ShellViewport) -> Self {
        let available_height = viewport.height.saturating_sub(GLOBAL_CHROME_ROWS);
        let terminal_height = if available_height < 3 {
            0
        } else {
            (available_height.saturating_mul(2) / 5).clamp(1, MAX_TERMINAL_HEIGHT)
        };

        Self {
            sidebar: if viewport.width >= SIDEBAR_BREAKPOINT {
                RegionVisibility::Visible
            } else {
                RegionVisibility::Hidden
            },
            preview: if viewport.width >= PREVIEW_BREAKPOINT {
                RegionVisibility::Visible
            } else {
                RegionVisibility::Hidden
            },
            sidebar_width: SIDEBAR_WIDTH,
            preview_width: PREVIEW_WIDTH,
            terminal_height,
        }
    }

    /// Whether the sidebar is visible.
    #[must_use]
    pub(crate) const fn shows_sidebar(self) -> bool {
        matches!(self.sidebar, RegionVisibility::Visible)
    }

    /// Whether the preview is visible.
    #[must_use]
    pub(crate) const fn shows_preview(self) -> bool {
        matches!(self.preview, RegionVisibility::Visible)
    }

    /// The sidebar width in cells.
    #[must_use]
    pub(crate) const fn sidebar_width(self) -> u16 {
        self.sidebar_width
    }

    /// The preview width in cells.
    #[must_use]
    pub(crate) const fn preview_width(self) -> u16 {
        self.preview_width
    }

    /// The terminal drawer height in cells.
    #[must_use]
    pub(crate) const fn terminal_height(self) -> u16 {
        self.terminal_height
    }
}

#[cfg(test)]
mod tests {
    use super::{ShellLayout, ShellViewport};

    #[test]
    fn the_file_area_stays_visible_at_narrow_widths() {
        let layout = ShellLayout::calculate(ShellViewport { width: 20, height: 8 });

        assert!(!layout.shows_sidebar());
        assert!(!layout.shows_preview());
    }

    #[test]
    fn the_sidebar_appears_at_its_breakpoint() {
        let narrow = ShellLayout::calculate(ShellViewport { width: 59, height: 24 });
        let visible = ShellLayout::calculate(ShellViewport { width: 60, height: 24 });

        assert!(!narrow.shows_sidebar());
        assert!(visible.shows_sidebar());
    }

    #[test]
    fn the_preview_appears_at_its_breakpoint() {
        let narrow = ShellLayout::calculate(ShellViewport { width: 99, height: 24 });
        let visible = ShellLayout::calculate(ShellViewport { width: 100, height: 24 });

        assert!(!narrow.shows_preview());
        assert!(visible.shows_preview());
    }

    #[test]
    fn the_terminal_drawer_never_takes_more_than_forty_percent() {
        let layout = ShellLayout::calculate(ShellViewport { width: 80, height: 24 });
        let available_height = 23;

        assert_eq!(layout.terminal_height(), 9);
        assert!(layout.terminal_height() * 5 <= available_height * 2);
    }

    #[test]
    fn the_terminal_drawer_has_a_small_height_cap() {
        let layout = ShellLayout::calculate(ShellViewport { width: 80, height: 100 });

        assert_eq!(layout.terminal_height(), 12);
    }

    #[test]
    fn the_terminal_drawer_stays_within_forty_percent_at_very_small_heights() {
        let layout = ShellLayout::calculate(ShellViewport { width: 80, height: 5 });
        let available_height = 4;

        assert_eq!(layout.terminal_height(), 1);
        assert!(layout.terminal_height() * 5 <= available_height * 2);
    }

    #[test]
    fn the_terminal_drawer_uses_the_space_after_the_notice_row() {
        let layout = ShellLayout::calculate(ShellViewport { width: 80, height: 8 });

        assert_eq!(layout.terminal_height(), 2);
    }

    #[test]
    fn the_terminal_drawer_height_calculation_does_not_overflow() {
        let layout = ShellLayout::calculate(ShellViewport { width: 80, height: u16::MAX });

        assert_eq!(layout.terminal_height(), 12);
    }
}
