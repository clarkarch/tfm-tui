//! Validated browser preferences from the `[browser]` config section.

use crate::browser::geometry::WrapMode;
use crate::browser::{Preferences, SortDirection, SortMode};

/// The file view shown at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserView {
    /// The icon-tile grid.
    #[default]
    Grid,
    /// Compact rows.
    List,
}

impl BrowserView {
    /// Parse a view name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "grid" => Some(Self::Grid),
            "list" => Some(Self::List),
            _ => None,
        }
    }

    /// The config name of this view.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
        }
    }
}

/// The validated browser preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserSettings {
    show_hidden: bool,
    sort: SortMode,
    direction: SortDirection,
    zoom: i8,
    view: BrowserView,
    wrap: WrapMode,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            show_hidden: false,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            zoom: 0,
            view: BrowserView::Grid,
            wrap: WrapMode::Truncate,
        }
    }
}

impl BrowserSettings {
    /// Build one validated browser snapshot.
    #[must_use]
    pub const fn new(
        show_hidden: bool,
        sort: SortMode,
        direction: SortDirection,
        zoom: i8,
        view: BrowserView,
        wrap: WrapMode,
    ) -> Self {
        Self { show_hidden, sort, direction, zoom, view, wrap }
    }

    /// Project into the pure browser preferences.
    #[must_use]
    pub const fn preferences(self) -> Preferences {
        Preferences { show_hidden: self.show_hidden, sort: self.sort, direction: self.direction, zoom: self.zoom }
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

    /// The label wrap mode.
    #[must_use]
    pub const fn wrap(self) -> WrapMode {
        self.wrap
    }
}

#[cfg(test)]
mod tests {
    use super::{BrowserSettings, BrowserView};
    use crate::browser::geometry::WrapMode;
    use crate::browser::{SortDirection, SortMode};

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = BrowserSettings::default();
        assert!(!settings.show_hidden());
        assert_eq!(settings.sort(), SortMode::Name);
        assert_eq!(settings.direction(), SortDirection::Ascending);
        assert_eq!(settings.zoom(), 0);
        assert_eq!(settings.view(), BrowserView::Grid);
        assert_eq!(settings.wrap(), WrapMode::Truncate);
    }

    #[test]
    fn parse_rejects_unknown_names() {
        assert!(BrowserView::parse("cards").is_none());
        assert!(BrowserView::parse("grid").is_some());
    }
}
