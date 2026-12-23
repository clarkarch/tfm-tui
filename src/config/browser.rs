//! Validated file-view preferences from the `[file-view]` config section.

use std::fmt;

use crate::browser::geometry::{BrowserLayout, ZOOM_MAX, ZOOM_MIN};
use crate::browser::{Preferences, SortDirection, SortMode};

/// The file view shown at startup. The domain owns the type; config re-exports
/// it so schema rows and presets share one definition.
pub use crate::browser::ViewMode as BrowserView;

/// How a thumbnail fills its wide slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThumbnailFit {
    /// Keep the aspect ratio and letterbox inside the slot.
    #[default]
    Fit,
    /// Keep the aspect ratio and crop the overflow.
    Crop,
    /// Stretch to the slot.
    Stretch,
}

impl ThumbnailFit {
    /// Parse a stable thumbnail-fit name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownThumbnailFit`] when the value is not one of the names.
    pub fn parse(value: &str) -> Result<Self, UnknownThumbnailFit> {
        match value {
            "fit" => Ok(Self::Fit),
            "crop" => Ok(Self::Crop),
            "stretch" => Ok(Self::Stretch),
            _ => Err(UnknownThumbnailFit { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Crop => "crop",
            Self::Stretch => "stretch",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Crop => "Crop",
            Self::Stretch => "Stretch",
        }
    }
}

/// Explain why a thumbnail-fit name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownThumbnailFit {
    value: String,
}

impl UnknownThumbnailFit {
    /// The invalid thumbnail-fit value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownThumbnailFit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown thumbnail fit {:?}", self.value)
    }
}

impl std::error::Error for UnknownThumbnailFit {}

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
    thumbnail_fit: ThumbnailFit,
    tab_bar: bool,
    dual_pane: bool,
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
            thumbnail_fit: ThumbnailFit::Fit,
            tab_bar: false,
            dual_pane: false,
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
        thumbnail_fit: ThumbnailFit,
        tab_bar: bool,
        dual_pane: bool,
    ) -> Self {
        Self {
            show_hidden,
            sort,
            direction,
            zoom: zoom.clamp(ZOOM_MIN, ZOOM_MAX),
            view,
            layout,
            type_to_search,
            search_arrow_navigation,
            recursive_search,
            match_highlight,
            hidden_muted,
            folder_icons,
            thumbnail_fit,
            tab_bar,
            dual_pane,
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

    /// How thumbnails fill their wide slot.
    #[must_use]
    pub const fn thumbnail_fit(self) -> ThumbnailFit {
        self.thumbnail_fit
    }

    /// Whether the tab strip is forced visible with one tab.
    #[must_use]
    pub const fn tab_bar(self) -> bool {
        self.tab_bar
    }

    /// Whether two file panes are shown side by side.
    #[must_use]
    pub const fn dual_pane(self) -> bool {
        self.dual_pane
    }
}

#[cfg(test)]
mod tests {
    use super::{BrowserSettings, BrowserView, ThumbnailFit};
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
        assert_eq!(settings.thumbnail_fit(), ThumbnailFit::Fit);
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
            ThumbnailFit::Fit,
            false,
            false,
        );
        assert_eq!(settings.preferences().view, BrowserView::List);
    }

    #[test]
    fn the_zoom_is_clamped_to_the_documented_range() {
        use crate::browser::geometry::{ZOOM_MAX, ZOOM_MIN};

        let build = |zoom: i8| {
            BrowserSettings::new(
                false,
                SortMode::Name,
                SortDirection::Ascending,
                zoom,
                BrowserView::Grid,
                BrowserLayout::default(),
                true,
                true,
                false,
                true,
                true,
                true,
                ThumbnailFit::Fit,
                false,
                false,
            )
        };
        assert_eq!(build(99).zoom(), ZOOM_MAX);
        assert_eq!(build(-99).zoom(), ZOOM_MIN);
        assert_eq!(build(2).zoom(), 2);
    }

    #[test]
    fn every_public_thumbnail_fit_parses() {
        assert_eq!(ThumbnailFit::parse("fit").expect("fit parses"), ThumbnailFit::Fit);
        assert_eq!(ThumbnailFit::parse("crop").expect("crop parses"), ThumbnailFit::Crop);
        assert_eq!(ThumbnailFit::parse("stretch").expect("stretch parses"), ThumbnailFit::Stretch);
        assert!(ThumbnailFit::parse("cover").is_err());
    }
}
