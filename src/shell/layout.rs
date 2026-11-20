//! Pure layout rules for the app shell.
//!
//! Floating profiles own the preferred dimensions and the style-dependent
//! chrome calculation. The view layer uses the returned content dimensions
//! instead of repeating border and padding arithmetic.

use crate::config::UiStyle;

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
    /// Derive the shell layout for a terminal size and sidebar width.
    #[must_use]
    pub(crate) fn calculate(
        viewport: ShellViewport,
        sidebar_width: u16,
        preview_open: bool,
        preview_width: u16,
    ) -> Self {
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
            preview: if preview_open && viewport.width >= PREVIEW_BREAKPOINT {
                RegionVisibility::Visible
            } else {
                RegionVisibility::Hidden
            },
            sidebar_width,
            preview_width,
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

    /// The usable sidebar content size for place rows.
    ///
    /// Subtracts the Outline border and the wordmark header row. The notice
    /// row and terminal drawer stay reserved as in [`Self::calculate`]. Row
    /// padding is handled inside each row, not here.
    #[must_use]
    pub(crate) fn sidebar_content_size(
        self,
        viewport: ShellViewport,
        terminal_open: bool,
        ui_style: UiStyle,
    ) -> (u16, u16) {
        let (horizontal_chrome, vertical_chrome) = match ui_style {
            UiStyle::Solid => (0, 0),
            UiStyle::Outline => (2, 2),
        };
        let width = self.sidebar_width.saturating_sub(horizontal_chrome);
        let height = viewport
            .height
            .saturating_sub(GLOBAL_CHROME_ROWS)
            .saturating_sub(if terminal_open { self.terminal_height } else { 0 })
            .saturating_sub(1)
            .saturating_sub(vertical_chrome);
        (width, height)
    }

    /// The usable file-browser content size for grid and list geometry.
    ///
    /// Subtracts the visible side regions, the directory and status bars, the
    /// body padding, and the Outline border. The notice row stays reserved as
    /// in [`Self::calculate`]. A visible scrollbar may take one more column;
    /// page moves treat this size as the page estimate.
    #[must_use]
    pub(crate) fn file_content_size(
        self,
        viewport: ShellViewport,
        terminal_open: bool,
        ui_style: UiStyle,
    ) -> (u16, u16) {
        let (horizontal_chrome, vertical_chrome) = match ui_style {
            UiStyle::Solid => (2, 0),
            UiStyle::Outline => (4, 2),
        };
        let mut width = viewport.width;
        if self.shows_sidebar() {
            width = width.saturating_sub(self.sidebar_width);
        }
        if self.shows_preview() {
            width = width.saturating_sub(self.preview_width);
        }
        let width = width.saturating_sub(horizontal_chrome);
        let height = viewport
            .height
            .saturating_sub(GLOBAL_CHROME_ROWS)
            .saturating_sub(if terminal_open { self.terminal_height } else { 0 })
            .saturating_sub(2)
            .saturating_sub(vertical_chrome);
        (width, height)
    }
}

/// The content shown in one floating panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatingPanelKind {
    /// The compact Escape menu.
    Root,
    /// The two-pane Settings panel.
    Settings,
    /// The compact Help panel.
    Help,
    /// The compact About panel.
    About,
}

/// The geometry profile used by one floating panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatingLayoutProfile {
    /// A fixed preferred width with a content-derived height.
    Portrait,
    /// A fixed preferred height with a viewport-derived width.
    Landscape,
}

/// The complete geometry for one floating panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FloatingPanelLayout {
    /// The left edge in terminal cells.
    pub(crate) left: u16,
    /// The top edge in terminal cells.
    pub(crate) top: u16,
    /// The panel width in terminal cells.
    pub(crate) width: u16,
    /// The panel height in terminal cells.
    pub(crate) height: u16,
    /// The usable content width after panel chrome.
    pub(crate) content_width: u16,
    /// The usable content height after panel chrome.
    pub(crate) content_height: u16,
    /// The profile used to derive the geometry.
    pub(crate) profile: FloatingLayoutProfile,
}

enum FloatingPanelSpec {
    Portrait { preferred_width: u16, content_height: u16 },
    Landscape { preferred_height: u16, min_width: u16, max_width: u16 },
}

impl FloatingPanelSpec {
    fn for_kind(kind: FloatingPanelKind) -> Self {
        match kind {
            FloatingPanelKind::Root => Self::Portrait { preferred_width: 36, content_height: 6 },
            FloatingPanelKind::Settings => Self::Landscape { preferred_height: 22, min_width: 64, max_width: 80 },
            FloatingPanelKind::Help => Self::Portrait { preferred_width: 52, content_height: 13 },
            FloatingPanelKind::About => Self::Portrait { preferred_width: 40, content_height: 9 },
        }
    }
}

/// Derive the floating-panel geometry for a terminal size.
#[must_use]
pub(crate) fn floating_panel_layout(
    viewport: ShellViewport,
    kind: FloatingPanelKind,
    ui_style: UiStyle,
) -> FloatingPanelLayout {
    let (horizontal_chrome, vertical_chrome) = match ui_style {
        UiStyle::Solid => (0, 2),
        UiStyle::Outline => (2, 4),
    };
    let (profile, width, height) = match FloatingPanelSpec::for_kind(kind) {
        FloatingPanelSpec::Portrait { preferred_width, content_height } => (
            FloatingLayoutProfile::Portrait,
            preferred_width.min(viewport.width),
            content_height.saturating_add(vertical_chrome).min(viewport.height),
        ),
        FloatingPanelSpec::Landscape { preferred_height, min_width, max_width } => {
            let desired_width = viewport.width.saturating_sub(4);
            let width = desired_width.clamp(min_width, max_width).min(viewport.width);
            (FloatingLayoutProfile::Landscape, width, preferred_height.min(viewport.height))
        }
    };
    FloatingPanelLayout {
        left: viewport.width.saturating_sub(width) / 2,
        top: viewport.height.saturating_sub(height) / 2,
        width,
        height,
        content_width: width.saturating_sub(horizontal_chrome),
        content_height: height.saturating_sub(vertical_chrome),
        profile,
    }
}

#[cfg(test)]
mod tests {
    use super::{FloatingLayoutProfile, FloatingPanelKind, ShellLayout, ShellViewport, floating_panel_layout};
    use crate::config::UiStyle;

    #[test]
    fn portrait_panels_keep_their_width_and_follow_their_content_height() {
        let viewport = ShellViewport { width: 100, height: 30 };
        let solid = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Solid);
        let outline = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Outline);

        assert_eq!(solid.profile, FloatingLayoutProfile::Portrait);
        assert_eq!(solid.width, 36);
        assert_eq!(solid.height, 8);
        assert_eq!(solid.content_width, 36);
        assert_eq!(solid.content_height, 6);
        assert_eq!(outline.width, 36);
        assert_eq!(outline.height, 10, "the Outline border needs two more rows");
        assert_eq!(outline.content_width, 34, "the Outline border needs two fewer columns");
        assert_eq!(outline.content_height, 6, "both styles keep the same content height");
    }

    #[test]
    fn help_and_about_keep_their_portrait_widths() {
        let viewport = ShellViewport { width: 100, height: 30 };
        let help = floating_panel_layout(viewport, FloatingPanelKind::Help, UiStyle::Solid);
        let about = floating_panel_layout(viewport, FloatingPanelKind::About, UiStyle::Solid);
        let outlined_help = floating_panel_layout(viewport, FloatingPanelKind::Help, UiStyle::Outline);
        let outlined_about = floating_panel_layout(viewport, FloatingPanelKind::About, UiStyle::Outline);

        assert_eq!(help.profile, FloatingLayoutProfile::Portrait);
        assert_eq!(help.width, 52);
        assert_eq!(help.height, 15);
        assert_eq!(outlined_help.width, 52);
        assert_eq!(outlined_help.height, 17);
        assert_eq!(about.profile, FloatingLayoutProfile::Portrait);
        assert_eq!(about.width, 40);
        assert_eq!(about.height, 11);
        assert_eq!(outlined_about.width, 40);
        assert_eq!(outlined_about.height, 13);
    }

    #[test]
    fn landscape_settings_keep_their_height_and_follow_the_viewport_width() {
        let wide = floating_panel_layout(
            ShellViewport { width: 120, height: 30 },
            FloatingPanelKind::Settings,
            UiStyle::Solid,
        );
        let medium =
            floating_panel_layout(ShellViewport { width: 70, height: 30 }, FloatingPanelKind::Settings, UiStyle::Solid);
        let outline = floating_panel_layout(
            ShellViewport { width: 120, height: 30 },
            FloatingPanelKind::Settings,
            UiStyle::Outline,
        );

        assert_eq!(wide.profile, FloatingLayoutProfile::Landscape);
        assert_eq!(wide.height, 22);
        assert_eq!(wide.width, 80);
        assert_eq!(wide.content_width, 80);
        assert_eq!(wide.content_height, 20);
        assert_eq!(medium.width, 66);
        assert_eq!(outline.width, 80);
        assert_eq!(outline.content_width, 78);
        assert_eq!(outline.content_height, 18);
    }

    #[test]
    fn floating_panels_clamp_to_short_and_narrow_viewports() {
        let viewport = ShellViewport { width: 20, height: 5 };
        let root = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Solid);
        let settings = floating_panel_layout(viewport, FloatingPanelKind::Settings, UiStyle::Solid);

        assert_eq!(root.width, 20);
        assert_eq!(root.height, 5);
        assert_eq!(settings.width, 20);
        assert_eq!(settings.height, 5);
        assert!(root.left + root.width <= viewport.width);
        assert!(root.top + root.height <= viewport.height);
        assert!(settings.left + settings.width <= viewport.width);
        assert!(settings.top + settings.height <= viewport.height);
    }

    #[test]
    fn the_file_area_stays_visible_at_narrow_widths() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 20, height: 8 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        assert!(!layout.shows_sidebar());
        assert!(!layout.shows_preview());
    }

    #[test]
    fn the_sidebar_appears_at_its_breakpoint() {
        let narrow = ShellLayout::calculate(
            ShellViewport { width: 59, height: 24 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );
        let visible = ShellLayout::calculate(
            ShellViewport { width: 60, height: 24 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        assert!(!narrow.shows_sidebar());
        assert!(visible.shows_sidebar());
    }

    #[test]
    fn a_closed_preview_stays_hidden_at_wide_widths() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 120, height: 24 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );
        assert!(!layout.shows_preview(), "the preview starts closed");
    }

    #[test]
    fn the_preview_appears_at_its_breakpoint() {
        let narrow = ShellLayout::calculate(
            ShellViewport { width: 99, height: 24 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );
        let visible = ShellLayout::calculate(
            ShellViewport { width: 100, height: 24 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        assert!(!narrow.shows_preview());
        assert!(visible.shows_preview());
    }

    #[test]
    fn the_terminal_drawer_never_takes_more_than_forty_percent() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 80, height: 24 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );
        let available_height = 23;

        assert_eq!(layout.terminal_height(), 9);
        assert!(layout.terminal_height() * 5 <= available_height * 2);
    }

    #[test]
    fn the_terminal_drawer_has_a_small_height_cap() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 80, height: 100 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        assert_eq!(layout.terminal_height(), 12);
    }

    #[test]
    fn the_terminal_drawer_stays_within_forty_percent_at_very_small_heights() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 80, height: 5 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );
        let available_height = 4;

        assert_eq!(layout.terminal_height(), 1);
        assert!(layout.terminal_height() * 5 <= available_height * 2);
    }

    #[test]
    fn the_terminal_drawer_uses_the_space_after_the_notice_row() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 80, height: 8 },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        assert_eq!(layout.terminal_height(), 2);
    }

    #[test]
    fn the_terminal_drawer_height_calculation_does_not_overflow() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 80, height: u16::MAX },
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        assert_eq!(layout.terminal_height(), 12);
    }

    #[test]
    fn sidebar_content_subtracts_the_header_and_outline_border() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        let (width, height) = layout.sidebar_content_size(viewport, false, UiStyle::Solid);
        assert_eq!(width, 24);
        assert_eq!(height, 24 - 1 - 1, "the notice row and the wordmark header");

        let (outline_width, outline_height) = layout.sidebar_content_size(viewport, false, UiStyle::Outline);
        assert_eq!(outline_width, 22);
        assert_eq!(outline_height, height - 2);

        let (_, with_terminal) = layout.sidebar_content_size(viewport, true, UiStyle::Solid);
        assert_eq!(with_terminal, height - layout.terminal_height());
    }

    #[test]
    fn file_content_subtracts_regions_bars_and_chrome() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        let (width, height) = layout.file_content_size(viewport, false, UiStyle::Solid);
        assert_eq!(width, 120 - 24 - 40 - 2);
        assert_eq!(height, 24 - 1 - 2);

        let (outline_width, outline_height) = layout.file_content_size(viewport, false, UiStyle::Outline);
        assert_eq!(outline_width, width - 2);
        assert_eq!(outline_height, height - 2);

        let (_, with_terminal) = layout.file_content_size(viewport, true, UiStyle::Solid);
        assert_eq!(with_terminal, height - layout.terminal_height());
    }

    #[test]
    fn file_content_stays_safe_at_tiny_sizes() {
        let viewport = ShellViewport { width: 10, height: 3 };
        let layout = ShellLayout::calculate(
            viewport,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
        );

        let (width, height) = layout.file_content_size(viewport, true, UiStyle::Outline);
        assert_eq!(width, 10 - 4);
        assert_eq!(height, 0);
    }
}
