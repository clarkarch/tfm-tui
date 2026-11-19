//! Validated browser preferences from the `[browser]` config section.

use crate::browser::geometry::BrowserLayout;
use crate::browser::{Preferences, SortDirection, SortMode};

/// The file view shown at startup. The domain owns the type; config re-exports
/// it so schema rows and presets share one definition.
pub use crate::browser::ViewMode as BrowserView;

/// The default double-click window in milliseconds.
pub const DOUBLE_CLICK_MS_DEFAULT: u16 = 300;
/// The inclusive double-click window range.
pub const DOUBLE_CLICK_MS_RANGE: (u16, u16) = (100, 2000);

/// The validated browser preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserSettings {
    show_hidden: bool,
    sort: SortMode,
    direction: SortDirection,
    zoom: i8,
    view: BrowserView,
    layout: BrowserLayout,
    double_click_ms: u16,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            show_hidden: false,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            zoom: 0,
            view: BrowserView::Grid,
            layout: BrowserLayout::default(),
            double_click_ms: DOUBLE_CLICK_MS_DEFAULT,
        }
    }
}

impl BrowserSettings {
    /// Build one validated browser snapshot.
    #[must_use]
    pub fn new(
        show_hidden: bool,
        sort: SortMode,
        direction: SortDirection,
        zoom: i8,
        view: BrowserView,
        layout: BrowserLayout,
        double_click_ms: u16,
    ) -> Self {
        Self {
            show_hidden,
            sort,
            direction,
            zoom,
            view,
            layout,
            double_click_ms: double_click_ms.clamp(DOUBLE_CLICK_MS_RANGE.0, DOUBLE_CLICK_MS_RANGE.1),
        }
    }

    /// Project into the pure browser preferences.
    #[must_use]
    pub const fn preferences(self) -> Preferences {
        Preferences {
            show_hidden: self.show_hidden,
            sort: self.sort,
            direction: self.direction,
            zoom: self.zoom,
            view: self.view,
        }
    }

    /// Whether dotfiles are visible.
    #[must_use]
    pub const fn show_hidden(self) -> bool {
        self.show_hidden
    }

    /// The startup sort mode.
    #[must_use]
    pub const fn sort(self) -> SortMode {
        self.sort
    }

    /// The startup sort direction.
    #[must_use]
    pub const fn direction(self) -> SortDirection {
        self.direction
    }

    /// The startup zoom level.
    #[must_use]
    pub const fn zoom(self) -> i8 {
        self.zoom
    }

    /// The startup view.
    #[must_use]
    pub const fn view(self) -> BrowserView {
        self.view
    }

    /// The configured file-view layout.
    #[must_use]
    pub const fn layout(self) -> BrowserLayout {
        self.layout
    }

    /// The double-click window in milliseconds.
    #[must_use]
    pub const fn double_click_ms(self) -> u16 {
        self.double_click_ms
    }
}

#[cfg(test)]
mod tests {
    use super::{BrowserSettings, BrowserView};
    use crate::browser::geometry::{BrowserLayout, TruncatePosition, WrapMode};
    use crate::browser::{SortDirection, SortMode};

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = BrowserSettings::default();
        assert!(!settings.show_hidden());
        assert_eq!(settings.sort(), SortMode::Name);
        assert_eq!(settings.direction(), SortDirection::Ascending);
        assert_eq!(settings.zoom(), 0);
        assert_eq!(settings.view(), BrowserView::Grid);
        assert_eq!(settings.double_click_ms(), super::DOUBLE_CLICK_MS_DEFAULT);
        assert_eq!(super::DOUBLE_CLICK_MS_DEFAULT, 300);
        assert_eq!(settings.layout().wrap(), WrapMode::None);
        assert_eq!(settings.layout().truncate(), TruncatePosition::Right);
        assert_eq!(settings.layout().tile_width(), 16);
        assert_eq!(settings.layout().tile_height(), 4);
        assert_eq!(settings.layout().icon_size(), 2);
        assert_eq!(settings.layout().list_row_height(), 1);
    }

    #[test]
    fn parse_rejects_unknown_names() {
        assert!(BrowserView::parse("cards").is_none());
        assert!(BrowserView::parse("grid").is_some());
    }

    #[test]
    fn the_view_projects_into_the_browser_preferences() {
        let settings = BrowserSettings::new(
            false,
            SortMode::Name,
            SortDirection::Ascending,
            0,
            BrowserView::List,
            BrowserLayout::default(),
            super::DOUBLE_CLICK_MS_DEFAULT,
        );
        assert_eq!(settings.preferences().view, BrowserView::List);
    }
}
