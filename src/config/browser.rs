//! Validated file-view preferences from the `[file-view]` config section.

use crate::browser::geometry::BrowserLayout;
use crate::browser::{Preferences, SortDirection, SortMode};

/// The file view shown at startup. The domain owns the type; config re-exports
/// it so schema rows and presets share one definition.
pub use crate::browser::ViewMode as BrowserView;

/// The validated browser preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent file-view setting")]
pub struct BrowserSettings {
    show_hidden: bool,
    sort: SortMode,
    direction: SortDirection,
    zoom: i8,
    view: BrowserView,
    layout: BrowserLayout,
    type_to_search: bool,
    search_arrow_navigation: bool,
    recursive_search: bool,
    match_highlight: bool,
    hidden_muted: bool,
    folder_icons: bool,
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
            type_to_search: true,
            search_arrow_navigation: true,
            recursive_search: false,
            match_highlight: true,
            hidden_muted: true,
            folder_icons: true,
        }
    }
}

impl BrowserSettings {
    /// Build one validated browser snapshot.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "one validated field per file-view setting")]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent settings")]
    pub fn new(
        show_hidden: bool,
        sort: SortMode,
        direction: SortDirection,
        zoom: i8,
        view: BrowserView,
        layout: BrowserLayout,
        type_to_search: bool,
        search_arrow_navigation: bool,
        recursive_search: bool,
        match_highlight: bool,
        hidden_muted: bool,
        folder_icons: bool,
    ) -> Self {
        Self {
            show_hidden,
            sort,
            direction,
            zoom,
            view,
            layout,
            type_to_search,
            search_arrow_navigation,
            recursive_search,
            match_highlight,
            hidden_muted,
            folder_icons,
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

    /// Whether a bare printable key starts a search.
    #[must_use]
    pub const fn type_to_search(self) -> bool {
        self.type_to_search
    }

    /// Whether arrows steer the file cursor while the search box owns input.
    #[must_use]
    pub const fn search_arrow_navigation(self) -> bool {
        self.search_arrow_navigation
    }

    /// Whether a search walks the subtree.
    #[must_use]
    pub const fn recursive_search(self) -> bool {
        self.recursive_search
    }

    /// Whether matched characters are highlighted.
    #[must_use]
    pub const fn match_highlight(self) -> bool {
        self.match_highlight
    }

    /// Whether dot-prefixed folders use the muted text color.
    #[must_use]
    pub const fn hidden_muted(self) -> bool {
        self.hidden_muted
    }

    /// Whether folder identity, lock, and link artwork is shown.
    #[must_use]
    pub const fn folder_icons(self) -> bool {
        self.folder_icons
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
        assert_eq!(settings.layout().wrap(), WrapMode::None);
        assert_eq!(settings.layout().truncate(), TruncatePosition::Right);
        assert_eq!(settings.layout().tile_width(), 20);
        assert_eq!(settings.layout().tile_height(), 5);
        assert_eq!(settings.layout().icon_size(), 3);
        assert_eq!(settings.layout().list_row_height(), 1);
        assert!(settings.match_highlight(), "highlighting starts on");
        assert!(settings.hidden_muted(), "hidden entries start muted");
        assert!(settings.folder_icons(), "folder icons start on");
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
            true,
            true,
            false,
            true,
            true,
            true,
        );
        assert_eq!(settings.preferences().view, BrowserView::List);
    }
}
