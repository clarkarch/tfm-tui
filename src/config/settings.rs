//! The pure Settings model used by the floating Settings panel.

use super::advanced::OverlayCorner;
use super::notification::NotificationSettings;
use super::schema::{
    AdvancedKey, BehaviorKey, ConfigKey, FileViewKey, NotificationKey, PreviewKey, SettingSpec, SettingsCategory,
    SidebarKey, StatusBarKey, TerminalKey, visible_specs,
};
use super::settings::labels::{mode_label, next_index, row_matches, theme_label};
use super::status_bar::{
    Alignment, BarPosition, CountStyle, SizeFormat, StatusBarSettings, StatusClick, StatusSurface,
};
use super::ui::{ThumbnailFit, TransparentBg, UiStyle};
use super::writer::ConfigChange;
use crate::browser::geometry::{
    BrowserLayout, ICON_SIZE_RANGE, LIST_ROW_HEIGHT_RANGE, LayoutChange, TILE_GAP_RANGE, TILE_HEIGHT_RANGE,
    TILE_WIDTH_RANGE, TruncatePosition, WrapMode,
};
use crate::config::TerminalSettings;
use crate::config::{DOUBLE_CLICK_MS_RANGE, PREVIEW_WIDTH_RANGE, SIDEBAR_WIDTH_RANGE, WHEEL_STEP_RANGE};
use crate::icons::{IconMode, IconSettings, IconStyle};
use crate::keys::action::Action;
use crate::keys::config::KeyConfig;
use crate::keys::presets::KeymapPreset;
use crate::theme::{ThemeMode, ThemeName, ThemeSettings, builtin_themes};

mod actions;
mod gate;
mod labels;
mod performance;

pub(crate) use labels::match_ranges;
/// Emit plain getters for a live settings snapshot. The field and the getter
/// share a name, so each setting stays one short table row.
macro_rules! settings_getters {
    ($owner:ty { $( $field:ident: $ty:ty ),* $(,)? }) => {
        impl $owner {
            $(
                #[must_use]
                pub(crate) const fn $field(&self) -> $ty {
                    self.$field
                }
            )*
        }
    };
}
pub(crate) use settings_getters;

/// The direction of a value adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingDirection {
    /// Move to the previous choice.
    Previous,
    /// Move to the next choice.
    Next,
}

/// A stable identity for a visible Settings row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsRowId {
    /// The built-in theme name row.
    ThemeName,
    /// The theme mode row.
    ThemeMode,
    /// The interface style row.
    UiStyle,
    /// The transparent background row.
    TransparentBg,
    /// The icon artwork style row.
    IconStyle,
    /// The thumbnail fit row.
    ThumbnailFit,
    /// The icon presentation mode row.
    IconMode,
    /// The grid tile width row.
    TileWidth,
    /// The gap between grid tiles.
    Gap,
    /// The grid tile height row.
    TileHeight,
    /// The grid icon size row.
    IconSize,
    /// The list row height row.
    ListRowHeight,
    /// The file-name wrap row.
    Wrap,
    /// The ellipsis position row.
    TruncatePosition,
    /// The places sidebar width row.
    SidebarWidth,
    /// The sidebar title row.
    SidebarTitle,
    /// The sidebar section titles row.
    SectionTitles,
    /// The sidebar XDG folder icons row.
    SidebarFolderIcons,
    /// The sidebar title position row.
    TitlePosition,
    /// The sidebar Recent row.
    ShowRecent,
    /// The sidebar Starred row.
    ShowStarred,
    /// The sidebar Trash row.
    ShowTrash,
    /// The sidebar user folders row.
    ShowUserDirs,
    /// The sidebar bookmarks row.
    ShowBookmarks,
    /// The sidebar devices row.
    ShowDevices,
    /// The double-click window row.
    DoubleClickMs,
    /// The drag threshold row.
    DragThresholdCells,
    /// The loading placeholder delay row.
    LoadingDelayMs,
    /// The wheel step per notch: list rows or grid cells.
    WheelStep,
    /// One embedded-terminal row.
    Terminal(TerminalKey),
    /// The preview pane width.
    PreviewWidth,
    /// Whether the preview starts open.
    PreviewEnabled,
    /// How preview code wraps.
    PreviewWrap,
    /// Whether the preview code gutter is shown.
    PreviewLineNumbers,
    /// What the preview header shows.
    PreviewInfo,
    /// Whether the preview header details line is shown.
    PreviewInfoDetails,
    /// Whether the preview header divider is shown.
    PreviewDivider,
    /// How a folder preview shows its entries.
    PreviewFolderStyle,
    /// Whether the counts above a folder tree are shown.
    PreviewFolderSummary,
    /// The branch connector style of a folder tree.
    PreviewTreeStyle,
    /// Whether folder preview entries show their icon.
    PreviewFolderIcons,
    /// Whether a bare printable key starts a search.
    TypeToSearch,
    /// Whether arrows steer the file cursor while the search box owns input.
    SearchArrowNavigation,
    /// Whether a search walks the subtree.
    RecursiveSearch,
    /// Whether matched characters are highlighted.
    MatchHighlight,
    /// Whether dot-prefixed folders use the muted text color.
    HiddenMuted,
    /// Whether folder identity, lock, and link artwork is shown.
    FolderIcons,
    /// Whether the status bar is visible.
    StatusEnabled,
    /// The status bar alignment.
    StatusAlign,
    /// The status bar padding.
    StatusPadding,
    /// The status bar surface.
    StatusSurface,
    /// How the status bar shows the count.
    StatusCount,
    /// Whether the status bar shows a size.
    StatusShowSize,
    /// The selected-size format.
    StatusSizeFormat,
    /// Whether the status bar shows hidden entries.
    StatusShowHidden,
    /// Whether the status bar shows a breakdown.
    StatusShowBreakdown,
    /// Whether the status bar shows the sort mode.
    StatusShowSort,
    /// Whether the status bar shows the view.
    StatusShowView,
    /// The status bar click action.
    StatusClick,
    /// The status bar position.
    StatusPosition,
    /// Whether transient messages are enabled.
    StatusTransient,
    /// The transient timeout.
    StatusTransientMs,
    /// Whether navigation opens a transient message.
    StatusTransientNavigation,
    /// Whether the native debug overlay is shown.
    DebugOverlay,
    /// The debug overlay corner.
    DebugOverlayCorner,
    /// Whether only the visible rows are mounted.
    WindowedRendering,
    /// Whether directory pages and search hits paint as they arrive.
    StreamedLoading,
    /// Whether wheel and focus scrolls glide.
    SmoothScrolling,
    /// The drain budget for one scroll burst.
    SmoothScrollMs,
    /// The toast duration.
    NotificationDurationMs,
    /// The desktop-notice policy.
    NotificationDesktop,
    /// Whether toast motion is enabled.
    NotificationAnimation,
    /// Whether thumbnails are generated.
    Thumbnails,
    /// The largest thumbnail source in MiB.
    ThumbnailFileCap,
    /// How the archive member index is cached.
    ArchiveIndexCache,
    /// The thumbnail cache mode.
    ThumbnailCache,
    /// The icon cache mode.
    IconCache,
    /// Whether right-click menus open.
    ContextEnabled,
    /// Whether menu rows show icons.
    ContextShowIcons,
    /// Whether menu rows show shortcut hints.
    ContextShowShortcuts,
    /// Whether labels carry the item count.
    ContextLabelCounts,
    /// Whether menus show a target header.
    ContextShowHeader,
    /// Whether menus offer Customize this menu.
    ContextShowCustomizeRow,
    /// Whether type-ahead filters rows.
    ContextTypeAhead,
    /// Whether reordering animates.
    ContextAnimateReorder,
    /// The reorder animation length.
    ContextReorderMs,
    /// The purpose-built reset-to-defaults row.
    ResetDefaults,
    /// The one-shot cache clear row.
    ClearCache,
    /// The keymap preset row.
    KeymapPreset,
    /// One action's binding row.
    Binding(Action),
}

impl SettingsRowId {
    /// Whether the row is a single action, so it shows no chevrons.
    pub(crate) const fn is_action(self) -> bool {
        matches!(self, Self::Binding(_) | Self::ResetDefaults | Self::ClearCache)
    }

    /// Whether the whole row is one button, so it shows no value cell and a
    /// click activates it instead of selecting it.
    pub(crate) const fn is_button(self) -> bool {
        matches!(self, Self::ResetDefaults | Self::ClearCache)
    }
}

/// One visible Settings row and its current value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsRow {
    /// The stable row identity.
    pub(crate) id: SettingsRowId,
    /// The owning category.
    pub(crate) category: SettingsCategory,
    /// The human-readable row label.
    pub(crate) label: &'static str,
    /// The short help text.
    pub(crate) help: &'static str,
    /// The visible tradeoff, when the setting has one.
    pub(crate) tradeoff: Option<&'static str>,
    /// The current human-readable value.
    pub(crate) value: String,
}

/// Declare the live settings snapshot once: the struct, its field docs, and the
/// constructor that takes every field as an argument.
macro_rules! settings_context {
    ($(
        $(#[$field_doc:meta])*
        $field:ident: $ty:ty,
    )*) => {
        /// The live values that Settings rows read without owning them.
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[allow(clippy::struct_excessive_bools, reason = "each bool is an independent live setting")]
        pub(crate) struct SettingsContext {
            $(
                $(#[$field_doc])*
                $field: $ty,
            )*
            /// How the archive member index is cached.
            archive_index_cache: crate::thumbs::CacheMode,
        }

        impl SettingsContext {
            /// Create a Settings context from the shell's authoritative values.
            #[must_use]
            #[allow(
                clippy::too_many_arguments,
                reason = "one snapshot of every live settings input; a builder would hide missing fields"
            )]
            #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent settings carried into the snapshot")]
            pub(crate) fn new($($field: $ty),*) -> Self {
                Self { $($field,)* archive_index_cache: crate::config::ARCHIVE_INDEX_CACHE_DEFAULT }
            }

            /// Carry the running archive index cache mode into this snapshot.
            #[must_use]
            pub(crate) fn with_archive_index_cache(mut self, mode: crate::thumbs::CacheMode) -> Self {
                self.archive_index_cache = mode;
                self
            }
        }
    };
}

settings_context! {
    /// The UI style.
    ui_style: UiStyle,
    /// The transparent background mode.
    transparent_bg: TransparentBg,
    /// How thumbnails fit their cell.
    thumbnail_fit: ThumbnailFit,
    /// The icon settings.
    icons: IconSettings,
    /// The browser layout.
    layout: BrowserLayout,
    /// The places sidebar settings.
    sidebar: super::sidebar::SidebarSettings,
    /// The double-click window in milliseconds.
    double_click_ms: u16,
    /// The movement in cells before a press becomes a drag.
    drag_threshold_cells: u16,
    /// The delay before the loading placeholder paints.
    loading_delay_ms: u16,
    /// The wheel step per notch.
    wheel_step: u16,
    /// The current file view.
    view: crate::config::BrowserView,
    /// The embedded-terminal settings.
    terminal: TerminalSettings,
    /// The preview pane width in cells.
    preview_width: u16,
    /// Whether the preview pane is open.
    preview_enabled: bool,
    /// How preview code wraps.
    preview_wrap: WrapMode,
    /// Whether the preview code gutter is shown.
    preview_line_numbers: bool,
    /// What the preview header shows.
    preview_info: crate::config::preview::InfoMode,
    /// Whether the preview header details line is shown.
    preview_info_details: bool,
    /// Whether the preview header divider is shown.
    preview_divider: bool,
    /// How a folder preview shows its entries.
    preview_folder_style: crate::config::preview::FolderStyle,
    /// Whether the counts above a folder tree are shown.
    preview_folder_summary: bool,
    /// The branch connector style of a folder tree.
    preview_tree_style: crate::config::preview::TreeStyle,
    /// Whether folder preview entries show their icon.
    preview_folder_icons: bool,
    /// Whether a bare printable key starts a search.
    type_to_search: bool,
    /// Whether arrows steer the file cursor while the search box owns input.
    search_arrow_navigation: bool,
    /// Whether a search walks the subtree.
    recursive_search: bool,
    /// Whether matched characters are highlighted.
    match_highlight: bool,
    /// Whether dot-prefixed folders use the muted text color.
    hidden_muted: bool,
    /// Whether folder artwork is shown.
    folder_icons: bool,
    /// The status bar settings.
    status_bar: StatusBarSettings,
    /// Whether the debug overlay is visible.
    overlay_visible: bool,
    /// The debug overlay corner.
    overlay_corner: OverlayCorner,
    /// Whether windowed rendering is on.
    windowed_rendering: bool,
    /// Whether streamed loading is on.
    streamed_loading: bool,
    /// Whether smooth scrolling is on.
    smooth_scrolling: bool,
    /// The smooth scroll duration in milliseconds.
    smooth_scroll_ms: u16,
    /// The notification settings.
    notifications: NotificationSettings,
    /// Whether thumbnails are enabled.
    thumbnails: bool,
    /// The largest thumbnail source in MiB.
    thumbnail_file_cap: u16,
    /// The thumbnail cache mode.
    thumbnail_cache: crate::thumbs::CacheMode,
    /// The running keybinding configuration.
    keys: KeyConfig,
    /// The live context menu document.
    context_menu: super::context_menu::ContextMenuSettings,
    /// The icon cache mode.
    icon_cache: crate::thumbs::CacheMode,
}

settings_getters! {
    SettingsContext {
        hidden_muted: bool,
        folder_icons: bool,
        status_bar: StatusBarSettings,
        windowed_rendering: bool,
        streamed_loading: bool,
        smooth_scrolling: bool,
        smooth_scroll_ms: u16,
        notifications: NotificationSettings,
        thumbnail_fit: ThumbnailFit,
        thumbnails: bool,
        thumbnail_file_cap: u16,
        thumbnail_cache: crate::thumbs::CacheMode,
        icon_cache: crate::thumbs::CacheMode,
        archive_index_cache: crate::thumbs::CacheMode,
    }
}

impl SettingsContext {
    /// The embedded-terminal settings.
    pub(crate) fn terminal(&self) -> &TerminalSettings {
        &self.terminal
    }

    /// The running keybinding configuration.
    pub(crate) fn keys(&self) -> &KeyConfig {
        &self.keys
    }

    /// The live context menu document.
    pub(crate) fn context_menu(&self) -> &super::context_menu::ContextMenuSettings {
        &self.context_menu
    }

    /// The running places sidebar settings.
    #[must_use]
    pub(crate) const fn sidebar(&self) -> super::sidebar::SidebarSettings {
        self.sidebar
    }

    /// The places sidebar width in cells.
    #[must_use]
    pub(crate) const fn sidebar_width(&self) -> u16 {
        self.sidebar.width()
    }

    /// The double-click window in milliseconds.
    #[must_use]
    pub(crate) fn double_click_ms(&self) -> u16 {
        self.double_click_ms
    }

    /// The movement in cells before a press becomes a drag.
    #[must_use]
    pub(crate) const fn drag_threshold_cells(&self) -> u16 {
        self.drag_threshold_cells
    }

    /// The delay before the loading placeholder paints.
    #[must_use]
    pub(crate) const fn loading_delay_ms(&self) -> u16 {
        self.loading_delay_ms
    }

    /// The wheel step per notch: list rows or grid cells.
    #[must_use]
    pub(crate) const fn wheel_step(&self) -> u16 {
        self.wheel_step
    }

    /// The current file view.
    #[must_use]
    pub(crate) const fn view(&self) -> crate::config::BrowserView {
        self.view
    }

    /// The preview pane width in cells.
    #[must_use]
    pub(crate) const fn preview_width(&self) -> u16 {
        self.preview_width
    }

    /// Whether the preview pane is open.
    #[must_use]
    pub(crate) const fn preview_enabled(&self) -> bool {
        self.preview_enabled
    }

    /// How preview code wraps.
    #[must_use]
    pub(crate) const fn preview_wrap(&self) -> WrapMode {
        self.preview_wrap
    }

    /// Whether the preview code gutter is shown.
    #[must_use]
    pub(crate) const fn preview_line_numbers(&self) -> bool {
        self.preview_line_numbers
    }

    /// What the preview header shows.
    #[must_use]
    pub(crate) const fn preview_info(&self) -> crate::config::preview::InfoMode {
        self.preview_info
    }

    /// Whether the preview header details line is shown.
    #[must_use]
    pub(crate) const fn preview_info_details(&self) -> bool {
        self.preview_info_details
    }

    /// Whether the preview header divider is shown.
    #[must_use]
    pub(crate) const fn preview_divider(&self) -> bool {
        self.preview_divider
    }

    /// How a folder preview shows its entries.
    #[must_use]
    pub(crate) const fn preview_folder_style(&self) -> crate::config::preview::FolderStyle {
        self.preview_folder_style
    }

    /// Whether the counts above a folder tree are shown.
    #[must_use]
    pub(crate) const fn preview_folder_summary(&self) -> bool {
        self.preview_folder_summary
    }

    /// The branch connector style of a folder tree.
    #[must_use]
    pub(crate) const fn preview_tree_style(&self) -> crate::config::preview::TreeStyle {
        self.preview_tree_style
    }

    /// Whether folder preview entries show their icon.
    #[must_use]
    pub(crate) const fn preview_folder_icons(&self) -> bool {
        self.preview_folder_icons
    }

    /// Whether a bare printable key starts a search.
    #[must_use]
    pub(crate) const fn type_to_search(&self) -> bool {
        self.type_to_search
    }

    /// Whether arrows steer the file cursor while the search box owns input.
    #[must_use]
    pub(crate) const fn search_arrow_navigation(&self) -> bool {
        self.search_arrow_navigation
    }

    /// Whether a search walks the subtree.
    #[must_use]
    pub(crate) const fn recursive_search(&self) -> bool {
        self.recursive_search
    }

    /// Whether matched characters are highlighted.
    #[must_use]
    pub(crate) const fn match_highlight(&self) -> bool {
        self.match_highlight
    }

    /// Whether the debug overlay is visible.
    #[must_use]
    pub(crate) const fn overlay_visible(&self) -> bool {
        self.overlay_visible
    }

    /// The debug overlay corner.
    #[must_use]
    pub(crate) const fn overlay_corner(&self) -> OverlayCorner {
        self.overlay_corner
    }

    /// The current icon presentation settings.
    #[must_use]
    pub(crate) fn icons(&self) -> IconSettings {
        self.icons
    }

    /// The current file-view layout.
    #[must_use]
    pub(crate) fn layout(&self) -> BrowserLayout {
        self.layout
    }
}

/// One validated Settings adjustment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsAdjustment {
    /// The next validated theme settings.
    pub(crate) settings: ThemeSettings,
    /// The exact config change to persist.
    pub(crate) change: ConfigChange,
}

/// The current theme values and their pure filtering and adjustment rules.
///
/// The running interface style and background mode are passed as context so
/// this model never owns a second copy of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsModel {
    settings: ThemeSettings,
}

impl SettingsModel {
    /// Create a model from validated theme settings.
    #[must_use]
    pub(crate) fn new(settings: ThemeSettings) -> Self {
        Self { settings }
    }

    /// Replace the current validated theme settings.
    /// The current validated theme settings.
    pub(crate) const fn theme_settings(&self) -> &ThemeSettings {
        &self.settings
    }

    pub(crate) fn replace_theme_settings(&mut self, settings: ThemeSettings) {
        self.settings = settings;
    }

    /// The visible categories in presentation order.
    #[must_use]
    pub(crate) fn categories() -> Vec<SettingsCategory> {
        let mut categories = Vec::new();
        for spec in visible_specs() {
            if !categories.contains(&spec.category) {
                categories.push(spec.category);
            }
        }
        if !categories.contains(&SettingsCategory::Advanced) {
            categories.push(SettingsCategory::Advanced);
        }
        categories
    }

    /// The visible rows that match a search query and category filter.
    ///
    /// A non-empty query searches every category; an empty query shows the
    /// selected category only.
    #[must_use]
    #[allow(clippy::too_many_lines, reason = "one exhaustive builder for every visible row shape")]
    pub(crate) fn rows(
        &self,
        query: &str,
        context: &SettingsContext,
        category: Option<SettingsCategory>,
    ) -> Vec<SettingsRow> {
        let query = query.trim().to_lowercase();
        let mut rows: Vec<SettingsRow> = visible_specs()
            .filter(|spec| category.is_none_or(|wanted| spec.category == wanted))
            .filter(|spec| gate_open(spec, context))
            .filter_map(|spec| self.row_for(spec, context))
            .filter(|row| row_matches(row, &query))
            .collect();
        if category.is_none_or(|wanted| wanted == SettingsCategory::Keys) {
            let table = context.keys().binding_table();
            for action in Action::all() {
                let shortcuts = table.get(action);
                let value = if shortcuts.is_empty() { "unbound".to_owned() } else { shortcuts.join(", ") };
                let row = SettingsRow {
                    id: SettingsRowId::Binding(action),
                    category: SettingsCategory::Keys,
                    label: action.label(),
                    help: action.help(),
                    tradeoff: None,
                    value,
                };
                if row_matches(&row, &query) {
                    rows.push(row);
                }
            }
        }
        if category.is_none_or(|wanted| wanted == SettingsCategory::Advanced) {
            rows.extend(actions::rows(&query));
        }
        rows
    }

    /// Produce the next validated settings and the exact config change.
    #[must_use]
    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch for every adjustable row")]
    pub(crate) fn adjust(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        match id {
            SettingsRowId::Terminal(key) => self.adjust_terminal(key, direction, context),
            SettingsRowId::ThemeName => {
                let current = self.settings.name().as_str();
                let mut choices = vec!["system".to_owned()];
                choices.extend(builtin_themes().map(|theme| theme.slug.to_owned()));
                let current_index = choices.iter().position(|choice| choice == current)?;
                let next_index = next_index(current_index, choices.len(), direction);
                let next_name = choices.get(next_index)?.clone();
                let name = ThemeName::parse(&next_name).ok()?;
                let settings = ThemeSettings::new(name, self.settings.mode(), self.settings.overrides().clone());
                let change = ConfigChange::ThemeName(settings.name().clone());
                Some(SettingsAdjustment { settings, change })
            }
            SettingsRowId::ThemeMode => {
                let choices = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light];
                let current_index = choices.iter().position(|choice| *choice == self.settings.mode())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let mode = *choices.get(next_index)?;
                let settings =
                    ThemeSettings::new(self.settings.name().clone(), mode, self.settings.overrides().clone());
                Some(SettingsAdjustment { settings, change: ConfigChange::ThemeMode(mode) })
            }
            SettingsRowId::UiStyle => {
                let choices = [UiStyle::Solid, UiStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.ui_style)?;
                let next_index = next_index(current_index, choices.len(), direction);
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::UiStyle(style) })
            }
            SettingsRowId::TransparentBg => {
                let choices = [TransparentBg::Off, TransparentBg::Force];
                let current_index = choices.iter().position(|choice| *choice == context.transparent_bg)?;
                let next_index = next_index(current_index, choices.len(), direction);
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::TransparentBg(mode) })
            }
            SettingsRowId::IconStyle => {
                let choices = [IconStyle::Filled, IconStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.icons.style())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconStyle(style) })
            }
            SettingsRowId::ThumbnailFit => {
                let choices = [ThumbnailFit::Fit, ThumbnailFit::Crop, ThumbnailFit::Stretch];
                let current_index = choices.iter().position(|choice| *choice == context.thumbnail_fit())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let fit = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::ThumbnailFit(fit) })
            }
            SettingsRowId::IconMode => {
                let choices = [IconMode::Raster, IconMode::Blocks, IconMode::Glyph];
                let current_index = choices.iter().position(|choice| *choice == context.icons.mode())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconMode(mode) })
            }
            SettingsRowId::TileWidth
            | SettingsRowId::TileHeight
            | SettingsRowId::Gap
            | SettingsRowId::IconSize
            | SettingsRowId::ListRowHeight
            | SettingsRowId::SidebarWidth
            | SettingsRowId::SidebarTitle
            | SettingsRowId::SectionTitles
            | SettingsRowId::SidebarFolderIcons
            | SettingsRowId::TitlePosition
            | SettingsRowId::ShowRecent
            | SettingsRowId::ShowStarred
            | SettingsRowId::ShowTrash
            | SettingsRowId::ShowUserDirs
            | SettingsRowId::ShowBookmarks
            | SettingsRowId::ShowDevices
            | SettingsRowId::DoubleClickMs
            | SettingsRowId::DragThresholdCells
            | SettingsRowId::LoadingDelayMs
            | SettingsRowId::WheelStep
            | SettingsRowId::PreviewWidth
            | SettingsRowId::PreviewEnabled
            | SettingsRowId::PreviewWrap
            | SettingsRowId::PreviewLineNumbers
            | SettingsRowId::PreviewInfo
            | SettingsRowId::PreviewInfoDetails
            | SettingsRowId::PreviewDivider
            | SettingsRowId::PreviewFolderStyle
            | SettingsRowId::PreviewFolderSummary
            | SettingsRowId::PreviewTreeStyle
            | SettingsRowId::PreviewFolderIcons
            | SettingsRowId::TypeToSearch
            | SettingsRowId::SearchArrowNavigation
            | SettingsRowId::RecursiveSearch
            | SettingsRowId::MatchHighlight
            | SettingsRowId::HiddenMuted
            | SettingsRowId::FolderIcons
            | SettingsRowId::Wrap
            | SettingsRowId::TruncatePosition => self.adjust_layout(id, direction, context),
            SettingsRowId::StatusEnabled
            | SettingsRowId::StatusAlign
            | SettingsRowId::StatusPadding
            | SettingsRowId::StatusSurface
            | SettingsRowId::StatusCount
            | SettingsRowId::StatusShowSize
            | SettingsRowId::StatusSizeFormat
            | SettingsRowId::StatusShowHidden
            | SettingsRowId::StatusShowBreakdown
            | SettingsRowId::StatusShowSort
            | SettingsRowId::StatusShowView
            | SettingsRowId::StatusClick
            | SettingsRowId::StatusPosition
            | SettingsRowId::StatusTransient
            | SettingsRowId::StatusTransientMs
            | SettingsRowId::StatusTransientNavigation => self.adjust_status(id, direction, context),
            SettingsRowId::DebugOverlay => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::DebugOverlay(!context.overlay_visible()),
            }),
            SettingsRowId::DebugOverlayCorner => choice_adjustment(
                self,
                &[
                    OverlayCorner::TopLeft,
                    OverlayCorner::TopRight,
                    OverlayCorner::BottomLeft,
                    OverlayCorner::BottomRight,
                ],
                context.overlay_corner(),
                direction,
                ConfigChange::DebugOverlayCorner,
            ),
            SettingsRowId::WindowedRendering
            | SettingsRowId::StreamedLoading
            | SettingsRowId::Thumbnails
            | SettingsRowId::ThumbnailFileCap
            | SettingsRowId::ThumbnailCache
            | SettingsRowId::IconCache
            | SettingsRowId::ArchiveIndexCache => self.adjust_performance(id, direction, context),
            SettingsRowId::SmoothScrolling => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::SmoothScrolling(!context.smooth_scrolling()),
            }),
            SettingsRowId::SmoothScrollMs => Some(size_adjustment(
                self,
                context.smooth_scroll_ms(),
                super::behavior::SMOOTH_SCROLL_MS_RANGE,
                20,
                direction,
                ConfigChange::SmoothScrollMs,
            )),
            SettingsRowId::NotificationDurationMs => Some(size_adjustment(
                self,
                context.notifications().duration().get(),
                super::notification::NOTIFICATION_DURATION_RANGE,
                250,
                direction,
                ConfigChange::NotificationDurationMs,
            )),
            SettingsRowId::NotificationDesktop => {
                let choices = [
                    super::notification::DesktopNoticePolicy::Auto,
                    super::notification::DesktopNoticePolicy::Always,
                    super::notification::DesktopNoticePolicy::Off,
                ];
                let current_index = choices.iter().position(|choice| *choice == context.notifications().desktop())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let policy = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::NotificationDesktop(policy),
                })
            }
            SettingsRowId::NotificationAnimation => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::NotificationAnimation(!context.notifications().animation()),
            }),
            SettingsRowId::ContextEnabled
            | SettingsRowId::ContextShowIcons
            | SettingsRowId::ContextShowShortcuts
            | SettingsRowId::ContextLabelCounts
            | SettingsRowId::ContextShowHeader
            | SettingsRowId::ContextShowCustomizeRow
            | SettingsRowId::ContextTypeAhead
            | SettingsRowId::ContextAnimateReorder => {
                let mut document = context.context_menu().clone();
                let next = !boolean_row(id, &document);
                match id {
                    SettingsRowId::ContextEnabled => document.set_enabled(next),
                    SettingsRowId::ContextShowIcons => document.set_show_icons(next),
                    SettingsRowId::ContextShowShortcuts => document.set_show_shortcuts(next),
                    SettingsRowId::ContextLabelCounts => document.set_label_counts(next),
                    SettingsRowId::ContextShowHeader => document.set_show_header(next),
                    SettingsRowId::ContextShowCustomizeRow => document.set_show_customize_row(next),
                    SettingsRowId::ContextTypeAhead => document.set_type_ahead(next),
                    _ => document.set_animate_reorder(next),
                }
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::ContextMenuDocument(document),
                })
            }
            SettingsRowId::ContextReorderMs => {
                let step = match direction {
                    SettingDirection::Previous => -10,
                    SettingDirection::Next => 10,
                };
                let value = context.context_menu().reorder_ms();
                let next = if step < 0 {
                    value.saturating_sub(10)
                } else {
                    value.saturating_add(10).min(crate::config::context_menu::REORDER_MS_MAX)
                };
                let mut document = context.context_menu().clone();
                document.set_reorder_ms(next);
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::ContextMenuDocument(document),
                })
            }
            SettingsRowId::KeymapPreset => {
                let choices = [KeymapPreset::Tfm, KeymapPreset::Yazi];
                let current_index = choices.iter().position(|choice| *choice == context.keys().preset())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let preset = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::KeymapPreset(preset) })
            }
            // Reset and clear run through activation; binding rows are remapped
            // through key capture, not cycled.
            SettingsRowId::ResetDefaults | SettingsRowId::ClearCache | SettingsRowId::Binding(_) => None,
        }
    }

    /// Adjust one layout, behavior, or wrap row.
    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch for every derived row")]
    fn adjust_layout(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        match id {
            SettingsRowId::TileWidth => {
                Some(size_adjustment(self, context.layout().tile_width(), TILE_WIDTH_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::TileWidth(value))
                }))
            }
            SettingsRowId::TileHeight => {
                Some(size_adjustment(self, context.layout().tile_height(), TILE_HEIGHT_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::TileHeight(value))
                }))
            }
            SettingsRowId::Gap => {
                Some(size_adjustment(self, context.layout().gap(), TILE_GAP_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::Gap(value))
                }))
            }
            SettingsRowId::IconSize => {
                Some(size_adjustment(self, context.layout().icon_size(), ICON_SIZE_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::IconSize(value))
                }))
            }
            SettingsRowId::ListRowHeight => Some(size_adjustment(
                self,
                context.layout().list_row_height(),
                LIST_ROW_HEIGHT_RANGE,
                1,
                direction,
                |value| ConfigChange::BrowserLayout(LayoutChange::ListRowHeight(value)),
            )),
            SettingsRowId::Wrap => {
                let choices = [WrapMode::None, WrapMode::Char, WrapMode::Word];
                let current_index = choices.iter().position(|choice| *choice == context.layout().wrap())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::BrowserLayout(LayoutChange::Wrap(mode)),
                })
            }
            SettingsRowId::SidebarWidth => Some(size_adjustment(
                self,
                context.sidebar_width(),
                SIDEBAR_WIDTH_RANGE,
                1,
                direction,
                ConfigChange::SidebarWidth,
            )),
            SettingsRowId::SidebarTitle
            | SettingsRowId::SectionTitles
            | SettingsRowId::SidebarFolderIcons
            | SettingsRowId::TitlePosition
            | SettingsRowId::ShowRecent
            | SettingsRowId::ShowStarred
            | SettingsRowId::ShowTrash
            | SettingsRowId::ShowUserDirs
            | SettingsRowId::ShowBookmarks
            | SettingsRowId::ShowDevices => self.adjust_sidebar_toggle(id, direction, context),
            SettingsRowId::DoubleClickMs => Some(size_adjustment(
                self,
                context.double_click_ms(),
                DOUBLE_CLICK_MS_RANGE,
                50,
                direction,
                ConfigChange::DoubleClickMs,
            )),
            SettingsRowId::DragThresholdCells => Some(size_adjustment(
                self,
                context.drag_threshold_cells(),
                crate::config::DRAG_THRESHOLD_CELLS_RANGE,
                1,
                direction,
                ConfigChange::DragThresholdCells,
            )),
            SettingsRowId::LoadingDelayMs => Some(size_adjustment(
                self,
                context.loading_delay_ms(),
                crate::config::LOADING_DELAY_MS_RANGE,
                50,
                direction,
                ConfigChange::LoadingDelayMs,
            )),
            SettingsRowId::WheelStep => Some(size_adjustment(
                self,
                context.wheel_step(),
                WHEEL_STEP_RANGE,
                1,
                direction,
                ConfigChange::WheelStep,
            )),
            SettingsRowId::PreviewWidth => Some(size_adjustment(
                self,
                context.preview_width(),
                PREVIEW_WIDTH_RANGE,
                5,
                direction,
                ConfigChange::PreviewWidth,
            )),
            SettingsRowId::PreviewEnabled => {
                let enabled = !context.preview_enabled();
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::PreviewEnabled(enabled),
                })
            }
            SettingsRowId::PreviewWrap => {
                let choices = [WrapMode::None, WrapMode::Char, WrapMode::Word];
                let current_index = choices.iter().position(|choice| *choice == context.preview_wrap())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::PreviewWrap(mode) })
            }
            SettingsRowId::PreviewLineNumbers => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewLineNumbers(!context.preview_line_numbers()),
            }),
            SettingsRowId::PreviewInfo => choice_adjustment(
                self,
                &[
                    crate::config::preview::InfoMode::Name,
                    crate::config::preview::InfoMode::Path,
                    crate::config::preview::InfoMode::Both,
                    crate::config::preview::InfoMode::None,
                ],
                context.preview_info(),
                direction,
                ConfigChange::PreviewInfo,
            ),
            SettingsRowId::PreviewInfoDetails => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewInfoDetails(!context.preview_info_details()),
            }),
            SettingsRowId::PreviewDivider => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewDivider(!context.preview_divider()),
            }),
            SettingsRowId::PreviewFolderStyle => choice_adjustment(
                self,
                &[crate::config::preview::FolderStyle::Tree, crate::config::preview::FolderStyle::List],
                context.preview_folder_style(),
                direction,
                ConfigChange::PreviewFolderStyle,
            ),
            SettingsRowId::PreviewFolderSummary => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewFolderSummary(!context.preview_folder_summary()),
            }),
            SettingsRowId::PreviewTreeStyle => choice_adjustment(
                self,
                &[
                    crate::config::preview::TreeStyle::Line,
                    crate::config::preview::TreeStyle::Rounded,
                    crate::config::preview::TreeStyle::Hybrid,
                    crate::config::preview::TreeStyle::Ascii,
                ],
                context.preview_tree_style(),
                direction,
                ConfigChange::PreviewTreeStyle,
            ),
            SettingsRowId::PreviewFolderIcons => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewFolderIcons(!context.preview_folder_icons()),
            }),
            SettingsRowId::TypeToSearch => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::TypeToSearch(!context.type_to_search()),
            }),
            SettingsRowId::SearchArrowNavigation => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::SearchArrowNavigation(!context.search_arrow_navigation()),
            }),
            SettingsRowId::RecursiveSearch => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::RecursiveSearch(!context.recursive_search()),
            }),
            SettingsRowId::MatchHighlight => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::MatchHighlight(!context.match_highlight()),
            }),
            SettingsRowId::HiddenMuted => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::HiddenMuted(!context.hidden_muted()),
            }),
            SettingsRowId::FolderIcons => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::FolderIcons(!context.folder_icons()),
            }),
            SettingsRowId::TruncatePosition => {
                let choices = [TruncatePosition::Left, TruncatePosition::Middle, TruncatePosition::Right];
                let current_index = choices.iter().position(|choice| *choice == context.layout().truncate())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let position = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::BrowserLayout(LayoutChange::Truncate(position)),
                })
            }
            _ => None,
        }
    }

    /// Adjust one status bar row.
    fn adjust_status(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let status = context.status_bar();
        let next = |current: bool, change: fn(bool) -> ConfigChange| {
            Some(SettingsAdjustment { settings: self.settings.clone(), change: change(!current) })
        };
        match id {
            SettingsRowId::StatusEnabled => next(status.enabled(), ConfigChange::StatusBarEnabled),
            SettingsRowId::StatusShowSize => next(status.show_size(), ConfigChange::StatusBarShowSize),
            SettingsRowId::StatusShowHidden => next(status.show_hidden(), ConfigChange::StatusBarShowHidden),
            SettingsRowId::StatusShowBreakdown => next(status.show_breakdown(), ConfigChange::StatusBarShowBreakdown),
            SettingsRowId::StatusShowSort => next(status.show_sort(), ConfigChange::StatusBarShowSort),
            SettingsRowId::StatusShowView => next(status.show_view(), ConfigChange::StatusBarShowView),
            SettingsRowId::StatusTransient => next(status.transient(), ConfigChange::StatusBarTransient),
            SettingsRowId::StatusTransientNavigation => {
                next(status.transient_navigation(), ConfigChange::StatusBarTransientNavigation)
            }
            SettingsRowId::StatusAlign => choice_adjustment(
                self,
                &[Alignment::Left, Alignment::Center, Alignment::Right],
                status.align(),
                direction,
                ConfigChange::StatusBarAlign,
            ),
            SettingsRowId::StatusSurface => choice_adjustment(
                self,
                &[StatusSurface::File, StatusSurface::Raised, StatusSurface::Transparent],
                status.surface(),
                direction,
                ConfigChange::StatusBarSurface,
            ),
            SettingsRowId::StatusCount => choice_adjustment(
                self,
                &[CountStyle::None, CountStyle::Selected, CountStyle::SelectedOfTotal],
                status.count(),
                direction,
                ConfigChange::StatusBarCount,
            ),
            SettingsRowId::StatusSizeFormat => choice_adjustment(
                self,
                &[SizeFormat::Human, SizeFormat::Bytes],
                status.size_format(),
                direction,
                ConfigChange::StatusBarSizeFormat,
            ),
            SettingsRowId::StatusClick => choice_adjustment(
                self,
                &[StatusClick::None, StatusClick::InvertSelection, StatusClick::ClearSelection],
                status.click(),
                direction,
                ConfigChange::StatusBarClick,
            ),
            SettingsRowId::StatusPosition => choice_adjustment(
                self,
                &[BarPosition::Bottom, BarPosition::Top],
                status.position(),
                direction,
                ConfigChange::StatusBarPosition,
            ),
            SettingsRowId::StatusPadding => Some(size_adjustment(
                self,
                status.padding(),
                super::status_bar::STATUS_PADDING_RANGE,
                1,
                direction,
                ConfigChange::StatusBarPadding,
            )),
            SettingsRowId::StatusTransientMs => Some(size_adjustment(
                self,
                status.transient_ms(),
                super::status_bar::TRANSIENT_MS_RANGE,
                250,
                direction,
                ConfigChange::StatusBarTransientMs,
            )),
            _ => None,
        }
    }

    /// Flip one sidebar toggle row.
    fn adjust_sidebar_toggle(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let visibility = context.sidebar().visibility();
        let (current, change): (bool, fn(bool) -> ConfigChange) = match id {
            SettingsRowId::SidebarTitle => {
                let choices = [
                    super::sidebar::SidebarTitle::Tfm,
                    super::sidebar::SidebarTitle::Files,
                    super::sidebar::SidebarTitle::None,
                ];
                let current_index = choices.iter().position(|choice| *choice == context.sidebar().title())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let title = *choices.get(next_index)?;
                return Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::SidebarTitle(title),
                });
            }
            SettingsRowId::SectionTitles => (context.sidebar().section_titles(), ConfigChange::SidebarSectionTitles),
            SettingsRowId::SidebarFolderIcons => (context.sidebar().folder_icons(), ConfigChange::SidebarFolderIcons),
            SettingsRowId::TitlePosition => {
                let choices = [
                    super::sidebar::TitlePosition::Left,
                    super::sidebar::TitlePosition::Middle,
                    super::sidebar::TitlePosition::Right,
                ];
                let current_index = choices.iter().position(|choice| *choice == context.sidebar().title_position())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let position = *choices.get(next_index)?;
                return Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::SidebarTitlePosition(position),
                });
            }
            SettingsRowId::ShowRecent => (visibility.recent(), ConfigChange::SidebarShowRecent),
            SettingsRowId::ShowStarred => (visibility.starred(), ConfigChange::SidebarShowStarred),
            SettingsRowId::ShowTrash => (visibility.trash(), ConfigChange::SidebarShowTrash),
            SettingsRowId::ShowUserDirs => (visibility.user_dirs(), ConfigChange::SidebarShowUserDirs),
            SettingsRowId::ShowBookmarks => (visibility.bookmarks(), ConfigChange::SidebarShowBookmarks),
            SettingsRowId::ShowDevices => (visibility.devices(), ConfigChange::SidebarShowDevices),
            _ => return None,
        };
        Some(SettingsAdjustment { settings: self.settings.clone(), change: change(!current) })
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive row map keeps every key in one place")]
    fn adjust_terminal(
        &self,
        key: TerminalKey,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let current = context.terminal();
        let change = match key {
            TerminalKey::Height => ConfigChange::TerminalHeight(step_size(
                current.height(),
                crate::config::TERMINAL_HEIGHT_RANGE,
                1,
                direction,
            )),
            TerminalKey::InsideFileView => ConfigChange::TerminalInsideFileView(!current.inside_file_view()),
            TerminalKey::ScrollbackMb => ConfigChange::TerminalScrollbackMb(step_size(
                current.scrollback_mb(),
                crate::config::TERMINAL_SCROLLBACK_MB_RANGE,
                1,
                direction,
            )),
            TerminalKey::ThemeSync => ConfigChange::TerminalThemeSync(!current.theme_sync()),
            TerminalKey::KeepOpenOnExit => ConfigChange::TerminalKeepOpenOnExit(!current.keep_open_on_exit()),
            TerminalKey::PasteOnDrop => ConfigChange::TerminalPasteOnDrop(!current.paste_on_drop()),
            TerminalKey::OpenAtHome => ConfigChange::TerminalOpenAtHome(!current.open_at_home()),
            TerminalKey::Shell => return None,
        };
        Some(SettingsAdjustment { settings: self.settings.clone(), change })
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive row map keeps every key in one place")]
    fn row_for(&self, spec: SettingSpec, context: &SettingsContext) -> Option<SettingsRow> {
        let id = match spec.key {
            ConfigKey::ThemeName => SettingsRowId::ThemeName,
            ConfigKey::ThemeMode => SettingsRowId::ThemeMode,
            ConfigKey::UiStyle => SettingsRowId::UiStyle,
            ConfigKey::TransparentBg => SettingsRowId::TransparentBg,
            ConfigKey::IconStyle => SettingsRowId::IconStyle,
            ConfigKey::IconTransparency | ConfigKey::ThemeOverride(_) | ConfigKey::Binding(_) => {
                return None;
            }
            ConfigKey::IconMode => SettingsRowId::IconMode,
            ConfigKey::ThumbnailFit => SettingsRowId::ThumbnailFit,
            ConfigKey::Sidebar(sidebar_key) => match sidebar_key {
                SidebarKey::Width => SettingsRowId::SidebarWidth,
                SidebarKey::Title => SettingsRowId::SidebarTitle,
                SidebarKey::SectionTitles => SettingsRowId::SectionTitles,
                SidebarKey::FolderIcons => SettingsRowId::SidebarFolderIcons,
                SidebarKey::TitlePosition => SettingsRowId::TitlePosition,
                SidebarKey::ShowRecent => SettingsRowId::ShowRecent,
                SidebarKey::ShowStarred => SettingsRowId::ShowStarred,
                SidebarKey::ShowTrash => SettingsRowId::ShowTrash,
                SidebarKey::ShowUserDirs => SettingsRowId::ShowUserDirs,
                SidebarKey::ShowBookmarks => SettingsRowId::ShowBookmarks,
                SidebarKey::ShowDevices => SettingsRowId::ShowDevices,
            },
            ConfigKey::Notification(notification_key) => match notification_key {
                NotificationKey::DurationMs => SettingsRowId::NotificationDurationMs,
                NotificationKey::Animation => SettingsRowId::NotificationAnimation,
                NotificationKey::Desktop => SettingsRowId::NotificationDesktop,
            },
            ConfigKey::KeymapPreset => SettingsRowId::KeymapPreset,
            ConfigKey::FileView(browser_key) => match browser_key {
                FileViewKey::TileWidth => SettingsRowId::TileWidth,
                FileViewKey::TileHeight => SettingsRowId::TileHeight,
                FileViewKey::Gap => SettingsRowId::Gap,
                FileViewKey::IconSize => SettingsRowId::IconSize,
                FileViewKey::ListRowHeight => SettingsRowId::ListRowHeight,
                FileViewKey::Wrap => SettingsRowId::Wrap,
                FileViewKey::TruncatePosition => SettingsRowId::TruncatePosition,
                FileViewKey::TypeToSearch => SettingsRowId::TypeToSearch,
                FileViewKey::SearchArrowNavigation => SettingsRowId::SearchArrowNavigation,
                FileViewKey::RecursiveSearch => SettingsRowId::RecursiveSearch,
                FileViewKey::MatchHighlight => SettingsRowId::MatchHighlight,
                FileViewKey::HiddenMuted => SettingsRowId::HiddenMuted,
                FileViewKey::FolderIcons => SettingsRowId::FolderIcons,
                FileViewKey::View
                | FileViewKey::ShowHidden
                | FileViewKey::Sort
                | FileViewKey::SortDirection
                | FileViewKey::Zoom => return None,
            },
            ConfigKey::Behavior(behavior_key) => match behavior_key {
                BehaviorKey::DoubleClickMs => SettingsRowId::DoubleClickMs,
                BehaviorKey::DragThresholdCells => SettingsRowId::DragThresholdCells,
                BehaviorKey::LoadingDelayMs => SettingsRowId::LoadingDelayMs,
                BehaviorKey::WheelStep => SettingsRowId::WheelStep,
                BehaviorKey::SmoothScrolling => SettingsRowId::SmoothScrolling,
                BehaviorKey::SmoothScrollMs => SettingsRowId::SmoothScrollMs,
            },
            ConfigKey::Terminal(terminal_key) => SettingsRowId::Terminal(terminal_key),
            ConfigKey::Preview(preview_key) => match preview_key {
                PreviewKey::Width => SettingsRowId::PreviewWidth,
                PreviewKey::Enabled => SettingsRowId::PreviewEnabled,
                PreviewKey::Wrap => SettingsRowId::PreviewWrap,
                PreviewKey::LineNumbers => SettingsRowId::PreviewLineNumbers,
                PreviewKey::Info => SettingsRowId::PreviewInfo,
                PreviewKey::InfoDetails => SettingsRowId::PreviewInfoDetails,
                PreviewKey::Divider => SettingsRowId::PreviewDivider,
                PreviewKey::FolderStyle => SettingsRowId::PreviewFolderStyle,
                PreviewKey::FolderSummary => SettingsRowId::PreviewFolderSummary,
                PreviewKey::TreeStyle => SettingsRowId::PreviewTreeStyle,
                PreviewKey::FolderIcons => SettingsRowId::PreviewFolderIcons,
            },
            ConfigKey::StatusBar(status_key) => match status_key {
                StatusBarKey::Enabled => SettingsRowId::StatusEnabled,
                StatusBarKey::Align => SettingsRowId::StatusAlign,
                StatusBarKey::Padding => SettingsRowId::StatusPadding,
                StatusBarKey::Surface => SettingsRowId::StatusSurface,
                StatusBarKey::Count => SettingsRowId::StatusCount,
                StatusBarKey::ShowSize => SettingsRowId::StatusShowSize,
                StatusBarKey::SizeFormat => SettingsRowId::StatusSizeFormat,
                StatusBarKey::ShowHidden => SettingsRowId::StatusShowHidden,
                StatusBarKey::ShowBreakdown => SettingsRowId::StatusShowBreakdown,
                StatusBarKey::ShowSort => SettingsRowId::StatusShowSort,
                StatusBarKey::ShowView => SettingsRowId::StatusShowView,
                StatusBarKey::Click => SettingsRowId::StatusClick,
                StatusBarKey::Position => SettingsRowId::StatusPosition,
                StatusBarKey::Transient => SettingsRowId::StatusTransient,
                StatusBarKey::TransientMs => SettingsRowId::StatusTransientMs,
                StatusBarKey::TransientNavigation => SettingsRowId::StatusTransientNavigation,
            },
            ConfigKey::Advanced(advanced_key) => match advanced_key {
                AdvancedKey::DebugOverlay => SettingsRowId::DebugOverlay,
                AdvancedKey::DebugOverlayCorner => SettingsRowId::DebugOverlayCorner,
            },
            ConfigKey::Performance(performance_key) => performance::row_id(performance_key),
            ConfigKey::ContextMenu(context_key) => match context_key {
                super::schema::ContextMenuKey::Enabled => SettingsRowId::ContextEnabled,
                super::schema::ContextMenuKey::ShowIcons => SettingsRowId::ContextShowIcons,
                super::schema::ContextMenuKey::ShowShortcuts => SettingsRowId::ContextShowShortcuts,
                super::schema::ContextMenuKey::LabelCounts => SettingsRowId::ContextLabelCounts,
                super::schema::ContextMenuKey::ShowHeader => SettingsRowId::ContextShowHeader,
                super::schema::ContextMenuKey::ShowCustomizeRow => SettingsRowId::ContextShowCustomizeRow,
                super::schema::ContextMenuKey::TypeAhead => SettingsRowId::ContextTypeAhead,
                super::schema::ContextMenuKey::AnimateReorder => SettingsRowId::ContextAnimateReorder,
                super::schema::ContextMenuKey::ReorderMs => SettingsRowId::ContextReorderMs,
            },
        };
        let value = self.row_value(id, context);
        Some(SettingsRow {
            id,
            category: spec.category,
            label: spec.label,
            help: spec.help,
            tradeoff: spec.tradeoff,
            value,
        })
    }

    /// The current human-readable value for one row.
    #[allow(clippy::too_many_lines, reason = "one exhaustive value map keeps every row in one place")]
    fn row_value(&self, id: SettingsRowId, context: &SettingsContext) -> String {
        match id {
            SettingsRowId::ThemeName => theme_label(self.settings.name()),
            SettingsRowId::ThemeMode => mode_label(self.settings.mode()),
            SettingsRowId::UiStyle => context.ui_style.label().to_owned(),
            SettingsRowId::TransparentBg => context.transparent_bg.label().to_owned(),
            SettingsRowId::IconStyle => context.icons.style().label().to_owned(),
            SettingsRowId::IconMode => context.icons.mode().label().to_owned(),
            SettingsRowId::ThumbnailFit => context.thumbnail_fit().label().to_owned(),
            SettingsRowId::TileWidth => format!("{} cells", context.layout().tile_width()),
            SettingsRowId::Gap => format!("{} cells", context.layout().gap()),
            SettingsRowId::TileHeight => format!("{} cells", context.layout().tile_height()),
            SettingsRowId::IconSize => format!("{} cells", context.layout().icon_size()),
            SettingsRowId::ListRowHeight => format!("{} cells", context.layout().list_row_height()),
            SettingsRowId::Wrap => context.layout().wrap().label().to_owned(),
            SettingsRowId::TruncatePosition => context.layout().truncate().label().to_owned(),
            SettingsRowId::SidebarWidth => format!("{} cells", context.sidebar_width()),
            SettingsRowId::SidebarTitle => context.sidebar().title().label().to_owned(),
            SettingsRowId::SectionTitles => on_off(context.sidebar().section_titles()),
            SettingsRowId::SidebarFolderIcons => on_off(context.sidebar().folder_icons()),
            SettingsRowId::TitlePosition => context.sidebar().title_position().label().to_owned(),
            SettingsRowId::ShowRecent => on_off(context.sidebar().visibility().recent()),
            SettingsRowId::ShowStarred => on_off(context.sidebar().visibility().starred()),
            SettingsRowId::ShowTrash => on_off(context.sidebar().visibility().trash()),
            SettingsRowId::ShowUserDirs => on_off(context.sidebar().visibility().user_dirs()),
            SettingsRowId::ShowBookmarks => on_off(context.sidebar().visibility().bookmarks()),
            SettingsRowId::ShowDevices => on_off(context.sidebar().visibility().devices()),
            SettingsRowId::DoubleClickMs => format!("{} ms", context.double_click_ms()),
            SettingsRowId::DragThresholdCells => format!("{} cells", context.drag_threshold_cells()),
            SettingsRowId::LoadingDelayMs => format!("{} ms", context.loading_delay_ms()),
            SettingsRowId::WheelStep => match context.view() {
                crate::config::BrowserView::Grid => format!("{} cells", context.wheel_step()),
                crate::config::BrowserView::List => format!("{} rows", context.wheel_step()),
            },
            SettingsRowId::Terminal(key) => match key {
                TerminalKey::Height => format!("{} rows", context.terminal().height()),
                TerminalKey::InsideFileView => on_off(context.terminal().inside_file_view()),
                TerminalKey::ScrollbackMb => format!("{} MiB", context.terminal().scrollback_mb()),
                TerminalKey::ThemeSync => on_off(context.terminal().theme_sync()),
                TerminalKey::KeepOpenOnExit => on_off(context.terminal().keep_open_on_exit()),
                TerminalKey::PasteOnDrop => on_off(context.terminal().paste_on_drop()),
                TerminalKey::OpenAtHome => on_off(context.terminal().open_at_home()),
                TerminalKey::Shell => {
                    if context.terminal().shell().is_empty() {
                        "$SHELL".to_owned()
                    } else {
                        context.terminal().shell().to_owned()
                    }
                }
            },
            SettingsRowId::PreviewWidth => format!("{} cells", context.preview_width()),
            SettingsRowId::PreviewEnabled => on_off(context.preview_enabled()),
            SettingsRowId::PreviewWrap => context.preview_wrap().label().to_owned(),
            SettingsRowId::PreviewLineNumbers => on_off(context.preview_line_numbers()),
            SettingsRowId::PreviewInfo => context.preview_info().label().to_owned(),
            SettingsRowId::PreviewInfoDetails => on_off(context.preview_info_details()),
            SettingsRowId::PreviewDivider => on_off(context.preview_divider()),
            SettingsRowId::PreviewFolderStyle => context.preview_folder_style().label().to_owned(),
            SettingsRowId::PreviewFolderSummary => on_off(context.preview_folder_summary()),
            SettingsRowId::PreviewTreeStyle => context.preview_tree_style().label().to_owned(),
            SettingsRowId::PreviewFolderIcons => on_off(context.preview_folder_icons()),
            SettingsRowId::TypeToSearch => on_off(context.type_to_search()),
            SettingsRowId::SearchArrowNavigation => on_off(context.search_arrow_navigation()),
            SettingsRowId::RecursiveSearch => on_off(context.recursive_search()),
            SettingsRowId::MatchHighlight => on_off(context.match_highlight()),
            SettingsRowId::HiddenMuted => on_off(context.hidden_muted()),
            SettingsRowId::FolderIcons => on_off(context.folder_icons()),
            SettingsRowId::StatusEnabled => on_off(context.status_bar().enabled()),
            SettingsRowId::StatusAlign => context.status_bar().align().label().to_owned(),
            SettingsRowId::StatusPadding => format!("{} cells", context.status_bar().padding()),
            SettingsRowId::StatusSurface => context.status_bar().surface().label().to_owned(),
            SettingsRowId::StatusCount => context.status_bar().count().label().to_owned(),
            SettingsRowId::StatusShowSize => on_off(context.status_bar().show_size()),
            SettingsRowId::StatusSizeFormat => context.status_bar().size_format().label().to_owned(),
            SettingsRowId::StatusShowHidden => on_off(context.status_bar().show_hidden()),
            SettingsRowId::StatusShowBreakdown => on_off(context.status_bar().show_breakdown()),
            SettingsRowId::StatusShowSort => on_off(context.status_bar().show_sort()),
            SettingsRowId::StatusShowView => on_off(context.status_bar().show_view()),
            SettingsRowId::StatusClick => context.status_bar().click().label().to_owned(),
            SettingsRowId::StatusPosition => context.status_bar().position().label().to_owned(),
            SettingsRowId::StatusTransient => on_off(context.status_bar().transient()),
            SettingsRowId::StatusTransientMs => format!("{} ms", context.status_bar().transient_ms()),
            SettingsRowId::StatusTransientNavigation => on_off(context.status_bar().transient_navigation()),
            SettingsRowId::DebugOverlay => on_off(context.overlay_visible()),
            SettingsRowId::DebugOverlayCorner => context.overlay_corner().label().to_owned(),
            SettingsRowId::WindowedRendering
            | SettingsRowId::StreamedLoading
            | SettingsRowId::Thumbnails
            | SettingsRowId::ThumbnailFileCap
            | SettingsRowId::ThumbnailCache
            | SettingsRowId::IconCache
            | SettingsRowId::ArchiveIndexCache => performance::row_value(id, context),
            SettingsRowId::SmoothScrolling => on_off(context.smooth_scrolling()),
            SettingsRowId::SmoothScrollMs => {
                if context.smooth_scroll_ms() == 0 {
                    "Instant".to_owned()
                } else {
                    format!("{} ms", context.smooth_scroll_ms())
                }
            }
            SettingsRowId::NotificationDurationMs => format!("{} ms", context.notifications().duration().get()),
            SettingsRowId::NotificationDesktop => context.notifications().desktop().label().to_owned(),
            SettingsRowId::NotificationAnimation => on_off(context.notifications().animation()),
            SettingsRowId::ContextEnabled => on_off(context.context_menu().enabled()),
            SettingsRowId::ContextShowIcons => on_off(context.context_menu().show_icons()),
            SettingsRowId::ContextShowShortcuts => on_off(context.context_menu().show_shortcuts()),
            SettingsRowId::ContextLabelCounts => on_off(context.context_menu().label_counts()),
            SettingsRowId::ContextShowHeader => on_off(context.context_menu().show_header()),
            SettingsRowId::ContextShowCustomizeRow => on_off(context.context_menu().show_customize_row()),
            SettingsRowId::ContextTypeAhead => on_off(context.context_menu().type_ahead()),
            SettingsRowId::ContextAnimateReorder => on_off(context.context_menu().animate_reorder()),
            SettingsRowId::ContextReorderMs => format!("{} ms", context.context_menu().reorder_ms()),
            // Reset, clear, and binding rows are built by their own modules;
            // this arm only keeps the match exhaustive over every row id.
            SettingsRowId::ResetDefaults | SettingsRowId::ClearCache | SettingsRowId::Binding(_) => String::new(),
            SettingsRowId::KeymapPreset => match context.keys().preset() {
                KeymapPreset::Tfm => "Tfm".to_owned(),
                KeymapPreset::Yazi => "Yazi".to_owned(),
            },
        }
    }
}

/// Whether a schema-declared gate is open for the live context.
fn gate_open(spec: &SettingSpec, context: &SettingsContext) -> bool {
    spec.gate.is_none_or(|gate| gate::is_open(&gate, context))
}

/// Cycle one choice setting through its ordered choices, wrapping at the ends.
fn choice_adjustment<T: Copy + PartialEq>(
    model: &SettingsModel,
    choices: &[T],
    current: T,
    direction: SettingDirection,
    change: fn(T) -> ConfigChange,
) -> Option<SettingsAdjustment> {
    let current_index = choices.iter().position(|choice| *choice == current)?;
    let next_index = next_index(current_index, choices.len(), direction);
    let value = *choices.get(next_index)?;
    Some(SettingsAdjustment { settings: model.settings.clone(), change: change(value) })
}

/// Step one integer setting through its inclusive range, wrapping at the ends.
fn size_adjustment(
    model: &SettingsModel,
    current: u16,
    range: (u16, u16),
    step: u16,
    direction: SettingDirection,
    change: fn(u16) -> ConfigChange,
) -> SettingsAdjustment {
    SettingsAdjustment { settings: model.settings.clone(), change: change(step_size(current, range, step, direction)) }
}

/// Step one bounded size, wrapping at both ends.
fn step_size(current: u16, range: (u16, u16), step: u16, direction: SettingDirection) -> u16 {
    match direction {
        SettingDirection::Previous => {
            if current <= range.0 {
                range.1
            } else {
                current.saturating_sub(step).max(range.0)
            }
        }
        SettingDirection::Next => {
            if current >= range.1 {
                range.0
            } else {
                current.saturating_add(step).min(range.1)
            }
        }
    }
}

/// The On/Off label for one boolean row.
fn on_off(enabled: bool) -> String {
    if enabled { "On".to_owned() } else { "Off".to_owned() }
}

fn boolean_row(id: SettingsRowId, document: &super::context_menu::ContextMenuSettings) -> bool {
    match id {
        SettingsRowId::ContextEnabled => document.enabled(),
        SettingsRowId::ContextShowIcons => document.show_icons(),
        SettingsRowId::ContextShowShortcuts => document.show_shortcuts(),
        SettingsRowId::ContextLabelCounts => document.label_counts(),
        SettingsRowId::ContextShowHeader => document.show_header(),
        SettingsRowId::ContextShowCustomizeRow => document.show_customize_row(),
        SettingsRowId::ContextTypeAhead => document.type_ahead(),
        SettingsRowId::ContextAnimateReorder => document.animate_reorder(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{SettingDirection, SettingsContext, SettingsModel, SettingsRowId};
    use crate::browser::geometry::{
        BrowserLayout, LIST_ROW_HEIGHT_RANGE, LayoutChange, TILE_WIDTH_RANGE, TruncatePosition, WrapMode,
    };
    use crate::config::NotificationSettings;
    use crate::config::advanced::OverlayCorner;
    use crate::config::schema::TerminalKey;
    use crate::config::ui::{ThumbnailFit, TransparentBg, UiStyle};
    use crate::config::writer::ConfigChange;
    use crate::icons::{IconMode, IconSettings, IconStyle};
    use crate::keys::config::KeyConfig;
    use crate::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

    fn model() -> SettingsModel {
        SettingsModel::new(ThemeSettings::default())
    }

    fn context(ui_style: UiStyle) -> SettingsContext {
        context_with_bg(ui_style, TransparentBg::Off)
    }

    fn context_with_bg(ui_style: UiStyle, transparent_bg: TransparentBg) -> SettingsContext {
        context_full(ui_style, transparent_bg, false, OverlayCorner::TopRight, true, true, true, true, 160)
    }

    #[allow(clippy::fn_params_excessive_bools, reason = "test-only snapshot builder carries independent live bools")]
    #[allow(clippy::too_many_arguments, reason = "test-only snapshot builder carries one argument per live field")]
    pub(super) fn context_full(
        ui_style: UiStyle,
        transparent_bg: TransparentBg,
        overlay_visible: bool,
        overlay_corner: OverlayCorner,
        windowed_rendering: bool,
        streamed_loading: bool,
        thumbnails: bool,
        smooth_scrolling: bool,
        smooth_scroll_ms: u16,
    ) -> SettingsContext {
        SettingsContext::new(
            ui_style,
            transparent_bg,
            ThumbnailFit::Fit,
            IconSettings::default(),
            BrowserLayout::default(),
            crate::config::SidebarSettings::default(),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::Grid,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default(),
            overlay_visible,
            overlay_corner,
            windowed_rendering,
            streamed_loading,
            smooth_scrolling,
            smooth_scroll_ms,
            NotificationSettings::default(),
            thumbnails,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        )
    }

    #[test]
    fn only_the_implemented_rows_are_visible() {
        let rows = model().rows("", &context(UiStyle::Solid), None);

        assert_eq!(rows.len(), 162);
        assert_eq!(rows[0].id, SettingsRowId::ThemeName);
        assert_eq!(rows[1].id, SettingsRowId::ThemeMode);
        assert_eq!(rows[2].id, SettingsRowId::UiStyle);
        assert_eq!(rows[3].id, SettingsRowId::TransparentBg);
        assert_eq!(rows[4].id, SettingsRowId::IconStyle);
        assert_eq!(rows[5].id, SettingsRowId::IconMode);
        assert_eq!(rows[6].id, SettingsRowId::ThumbnailFit);
        assert_eq!(rows[7].id, SettingsRowId::Wrap);
        assert_eq!(rows[8].id, SettingsRowId::TruncatePosition);
        assert_eq!(rows[9].id, SettingsRowId::TileWidth);
        assert_eq!(rows[10].id, SettingsRowId::TileHeight);
        assert_eq!(rows[11].id, SettingsRowId::Gap);
        assert_eq!(rows[12].id, SettingsRowId::IconSize);
        assert_eq!(rows[13].id, SettingsRowId::TypeToSearch);
        assert_eq!(rows[14].id, SettingsRowId::SearchArrowNavigation);
        assert_eq!(rows[15].id, SettingsRowId::RecursiveSearch);
        assert_eq!(rows[16].id, SettingsRowId::MatchHighlight);
        assert_eq!(rows[17].id, SettingsRowId::HiddenMuted);
        assert_eq!(rows[18].id, SettingsRowId::FolderIcons);
        assert_eq!(rows[19].id, SettingsRowId::SidebarWidth);
        assert_eq!(rows[20].id, SettingsRowId::SectionTitles);
        assert_eq!(rows[21].id, SettingsRowId::SidebarTitle);
        assert_eq!(rows[22].id, SettingsRowId::SidebarFolderIcons);
        assert_eq!(rows[23].id, SettingsRowId::ShowRecent);
        assert_eq!(rows[24].id, SettingsRowId::ShowStarred);
        assert_eq!(rows[25].id, SettingsRowId::ShowTrash);
        assert_eq!(rows[26].id, SettingsRowId::ShowUserDirs);
        assert_eq!(rows[27].id, SettingsRowId::ShowBookmarks);
        assert_eq!(rows[28].id, SettingsRowId::ShowDevices);
        assert_eq!(rows[29].id, SettingsRowId::PreviewWidth);
        assert_eq!(rows[30].id, SettingsRowId::PreviewEnabled);
        assert_eq!(rows[31].id, SettingsRowId::PreviewWrap);
        assert_eq!(rows[32].id, SettingsRowId::PreviewLineNumbers);
        assert_eq!(rows[33].id, SettingsRowId::PreviewInfo);
        assert_eq!(rows[34].id, SettingsRowId::PreviewInfoDetails);
        assert_eq!(rows[35].id, SettingsRowId::PreviewDivider);
        assert_eq!(rows[36].id, SettingsRowId::PreviewFolderStyle);
        assert_eq!(rows[37].id, SettingsRowId::PreviewFolderSummary);
        assert_eq!(rows[38].id, SettingsRowId::PreviewTreeStyle);
        assert_eq!(rows[39].id, SettingsRowId::PreviewFolderIcons);
        assert_eq!(rows[40].id, SettingsRowId::Terminal(TerminalKey::Height));
        assert_eq!(rows[41].id, SettingsRowId::Terminal(TerminalKey::InsideFileView));
        assert_eq!(rows[42].id, SettingsRowId::Terminal(TerminalKey::ScrollbackMb));
        assert_eq!(rows[43].id, SettingsRowId::Terminal(TerminalKey::ThemeSync));
        assert_eq!(rows[44].id, SettingsRowId::Terminal(TerminalKey::KeepOpenOnExit));
        assert_eq!(rows[45].id, SettingsRowId::Terminal(TerminalKey::PasteOnDrop));
        assert_eq!(rows[46].id, SettingsRowId::Terminal(TerminalKey::OpenAtHome));
        assert_eq!(rows[47].id, SettingsRowId::StatusEnabled);
        assert_eq!(rows[48].id, SettingsRowId::StatusAlign);
        assert_eq!(rows[49].id, SettingsRowId::StatusPadding);
        assert_eq!(rows[50].id, SettingsRowId::StatusSurface);
        assert_eq!(rows[51].id, SettingsRowId::StatusCount);
        assert_eq!(rows[52].id, SettingsRowId::StatusShowSize);
        assert_eq!(rows[53].id, SettingsRowId::StatusSizeFormat);
        assert_eq!(rows[54].id, SettingsRowId::StatusShowHidden);
        assert_eq!(rows[55].id, SettingsRowId::StatusShowBreakdown);
        assert_eq!(rows[56].id, SettingsRowId::StatusShowSort);
        assert_eq!(rows[57].id, SettingsRowId::StatusShowView);
        assert_eq!(rows[58].id, SettingsRowId::StatusClick);
        assert_eq!(rows[59].id, SettingsRowId::StatusPosition);
        assert_eq!(rows[60].id, SettingsRowId::StatusTransient);
        assert_eq!(rows[61].id, SettingsRowId::StatusTransientMs);
        assert_eq!(rows[62].id, SettingsRowId::StatusTransientNavigation);
        assert_eq!(rows[63].id, SettingsRowId::DoubleClickMs);
        assert_eq!(rows[64].id, SettingsRowId::DragThresholdCells);
        assert_eq!(rows[65].id, SettingsRowId::LoadingDelayMs);
        assert_eq!(rows[66].id, SettingsRowId::WheelStep);
        assert_eq!(rows[67].id, SettingsRowId::SmoothScrolling);
        assert_eq!(rows[68].id, SettingsRowId::SmoothScrollMs);
        assert_eq!(rows[69].id, SettingsRowId::NotificationDurationMs);
        assert_eq!(rows[70].id, SettingsRowId::NotificationDesktop);
        assert_eq!(rows[71].id, SettingsRowId::NotificationAnimation);
        assert_eq!(rows[72].id, SettingsRowId::KeymapPreset);
        assert_eq!(rows[73].id, SettingsRowId::ContextEnabled);
        assert_eq!(rows[74].id, SettingsRowId::ContextShowIcons);
        assert_eq!(rows[75].id, SettingsRowId::ContextShowShortcuts);
        assert_eq!(rows[76].id, SettingsRowId::ContextLabelCounts);
        assert_eq!(rows[77].id, SettingsRowId::ContextShowHeader);
        assert_eq!(rows[78].id, SettingsRowId::ContextShowCustomizeRow);
        assert_eq!(rows[79].id, SettingsRowId::ContextTypeAhead);
        assert_eq!(rows[80].id, SettingsRowId::ContextAnimateReorder);
        assert_eq!(rows[81].id, SettingsRowId::ContextReorderMs);
        assert_eq!(rows[82].id, SettingsRowId::WindowedRendering);
        assert_eq!(rows[83].id, SettingsRowId::StreamedLoading);
        assert_eq!(rows[84].id, SettingsRowId::Thumbnails);
        assert_eq!(rows[85].id, SettingsRowId::ThumbnailFileCap);
        assert_eq!(rows[86].id, SettingsRowId::ThumbnailCache);
        assert_eq!(rows[87].id, SettingsRowId::IconCache);
        assert_eq!(rows[88].id, SettingsRowId::ArchiveIndexCache);
        assert_eq!(rows[89].id, SettingsRowId::DebugOverlay);
        assert!(matches!(rows[90].id, SettingsRowId::Binding(_)));
        assert_eq!(rows[160].id, SettingsRowId::ClearCache);
        assert_eq!(rows[161].id, SettingsRowId::ResetDefaults);
        assert!(rows.iter().all(|row| row.label != "bg"));
        let keys = model().rows("", &context(UiStyle::Solid), Some(super::SettingsCategory::Keys));
        assert_eq!(keys.len(), 71);
        assert_eq!(keys[0].id, SettingsRowId::KeymapPreset);
    }

    #[test]
    fn clear_cache_is_a_button_before_reset_in_advanced() {
        let context = context(UiStyle::Solid);
        let rows = model().rows("", &context, Some(super::SettingsCategory::Advanced));
        let clear = rows.iter().position(|row| row.id == SettingsRowId::ClearCache).expect("the clear row exists");
        let reset = rows.iter().position(|row| row.id == SettingsRowId::ResetDefaults).expect("the reset row exists");
        assert_eq!(reset, clear + 1, "Reset stays the last action");
        assert_eq!(rows[clear].value, "", "an action has no value cell");

        assert!(SettingsRowId::ClearCache.is_action());
        assert!(SettingsRowId::ClearCache.is_button());
        assert!(SettingsRowId::ResetDefaults.is_action());
        assert!(SettingsRowId::ResetDefaults.is_button());
        assert!(SettingsRowId::Binding(crate::keys::action::Action::Quit).is_action());
        assert!(!SettingsRowId::Binding(crate::keys::action::Action::Quit).is_button());
        assert!(!SettingsRowId::ThemeName.is_action());
        assert!(!SettingsRowId::ThemeName.is_button());

        assert!(
            model().adjust(SettingsRowId::ClearCache, SettingDirection::Next, &context).is_none(),
            "a button is activated, never cycled"
        );
    }

    #[test]
    fn the_icon_cache_row_hides_in_glyph_mode() {
        let model = model();
        let normal = context(UiStyle::Solid);
        let rows = model.rows("", &normal, Some(super::SettingsCategory::Performance));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::IconCache), "the row shows in raster mode");

        let mut blocks = normal.clone();
        blocks.icons = IconSettings::new(IconStyle::Filled, crate::icons::IconTransparency::Flatten, IconMode::Blocks);
        let rows = model.rows("", &blocks, Some(super::SettingsCategory::Performance));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::IconCache), "half blocks still rasterize");

        let mut glyphs = normal;
        glyphs.icons = IconSettings::new(IconStyle::Filled, crate::icons::IconTransparency::Flatten, IconMode::Glyph);
        let rows = model.rows("", &glyphs, Some(super::SettingsCategory::Performance));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::IconCache), "glyph mode hides the row");
    }

    #[test]
    fn the_advanced_toggle_always_shows_and_gates_the_corner() {
        let off = context(UiStyle::Solid);
        let rows = model().rows("", &off, Some(super::SettingsCategory::Advanced));
        let toggle = rows.iter().find(|row| row.id == SettingsRowId::DebugOverlay).expect("the toggle always shows");
        assert_eq!(toggle.value, "Off");
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::DebugOverlayCorner));
        assert_eq!(
            SettingsModel::categories()
                .iter()
                .filter(|category| **category == super::SettingsCategory::Advanced)
                .count(),
            1,
            "the guarded trailing push never duplicates the category"
        );

        let on = context_full(
            UiStyle::Solid,
            TransparentBg::Off,
            true,
            OverlayCorner::BottomLeft,
            true,
            true,
            true,
            true,
            160,
        );
        let rows = model().rows("", &on, Some(super::SettingsCategory::Advanced));
        let toggle = rows.iter().find(|row| row.id == SettingsRowId::DebugOverlay).expect("the toggle shows");
        assert_eq!(toggle.value, "On");
        let corner = rows.iter().find(|row| row.id == SettingsRowId::DebugOverlayCorner).expect("the corner shows");
        assert_eq!(corner.value, "Bottom left");
    }

    #[test]
    fn adjusting_the_advanced_rows_flips_and_cycles() {
        let model = model();
        let off = context(UiStyle::Solid);
        let adjustment = model
            .adjust(SettingsRowId::DebugOverlay, SettingDirection::Next, &off)
            .expect("the overlay should flip on");
        assert_eq!(adjustment.change, ConfigChange::DebugOverlay(true));

        let on = context_full(
            UiStyle::Solid,
            TransparentBg::Off,
            true,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            true,
            160,
        );
        let adjustment = model
            .adjust(SettingsRowId::DebugOverlayCorner, SettingDirection::Next, &on)
            .expect("the corner should cycle");
        assert_eq!(adjustment.change, ConfigChange::DebugOverlayCorner(OverlayCorner::BottomLeft));
        let adjustment = model
            .adjust(SettingsRowId::DebugOverlayCorner, SettingDirection::Previous, &on)
            .expect("the corner should cycle back");
        assert_eq!(adjustment.change, ConfigChange::DebugOverlayCorner(OverlayCorner::TopLeft));
    }

    #[test]
    fn the_performance_category_holds_windowing_and_the_thumbnails() {
        let model = model();
        let on = context(UiStyle::Solid);
        let rows = model.rows("", &on, Some(super::SettingsCategory::Performance));
        assert_eq!(rows.len(), 7, "the category holds windowing, streaming, thumbnails, the cap, three caches");
        assert_eq!(rows[0].id, SettingsRowId::WindowedRendering);
        assert_eq!(rows[0].value, "On");
        assert_eq!(rows[1].id, SettingsRowId::StreamedLoading);
        assert_eq!(rows[1].value, "On");
        assert_eq!(rows[2].id, SettingsRowId::Thumbnails);
        assert_eq!(rows[2].value, "On");
        assert_eq!(rows[3].id, SettingsRowId::ThumbnailFileCap);
        assert_eq!(rows[3].value, "25 MiB");
        assert_eq!(rows[4].id, SettingsRowId::ThumbnailCache);
        assert_eq!(rows[4].value, "Disk");
        assert_eq!(rows[5].id, SettingsRowId::IconCache);
        assert_eq!(rows[5].value, "Disk");
        assert_eq!(rows[6].id, SettingsRowId::ArchiveIndexCache);
        assert_eq!(rows[6].value, "Memory");

        let off = context_full(
            UiStyle::Solid,
            TransparentBg::Off,
            false,
            OverlayCorner::TopRight,
            false,
            false,
            true,
            true,
            160,
        );
        let rows = model.rows("", &off, Some(super::SettingsCategory::Performance));
        assert_eq!(rows[0].value, "Off");
        assert_eq!(rows[1].value, "Off");

        let without = context_full(
            UiStyle::Solid,
            TransparentBg::Off,
            false,
            OverlayCorner::TopRight,
            true,
            true,
            false,
            true,
            160,
        );
        let rows = model.rows("", &without, Some(super::SettingsCategory::Performance));
        assert_eq!(rows.len(), 5, "the thumbnails gate hides its cap and cache rows, not the archive cache");
        assert_eq!(rows[2].value, "Off");

        let adjustment =
            model.adjust(SettingsRowId::WindowedRendering, SettingDirection::Next, &on).expect("the toggle flips");
        assert_eq!(adjustment.change, ConfigChange::WindowedRendering(false));
        let adjustment = model
            .adjust(SettingsRowId::StreamedLoading, SettingDirection::Next, &on)
            .expect("the streaming toggle flips");
        assert_eq!(adjustment.change, ConfigChange::StreamedLoading(false));
        let adjustment =
            model.adjust(SettingsRowId::Thumbnails, SettingDirection::Next, &on).expect("the thumbnail toggle flips");
        assert_eq!(adjustment.change, ConfigChange::Thumbnails(false));
        let adjustment =
            model.adjust(SettingsRowId::ThumbnailFileCap, SettingDirection::Next, &on).expect("the cap steps");
        assert_eq!(adjustment.change, ConfigChange::ThumbnailFileCap(26));
        let adjustment =
            model.adjust(SettingsRowId::ThumbnailCache, SettingDirection::Next, &on).expect("the cache cycles");
        assert_eq!(adjustment.change, ConfigChange::ThumbnailCache(crate::thumbs::CacheMode::Off));
        let adjustment =
            model.adjust(SettingsRowId::IconCache, SettingDirection::Next, &on).expect("the icon cache cycles");
        assert_eq!(adjustment.change, ConfigChange::IconCache(crate::thumbs::CacheMode::Off));
        let adjustment = model
            .adjust(SettingsRowId::ArchiveIndexCache, SettingDirection::Next, &on)
            .expect("the archive cache cycles");
        assert_eq!(adjustment.change, ConfigChange::ArchiveIndexCache(crate::thumbs::CacheMode::Off));
    }

    #[test]
    fn smooth_scrolling_sits_in_behavior_and_gates_its_duration() {
        let model = model();
        let on = context(UiStyle::Solid);
        let rows = model.rows("", &on, Some(super::SettingsCategory::Behavior));
        let toggle = rows.iter().find(|row| row.id == SettingsRowId::SmoothScrolling).expect("the toggle shows");
        assert_eq!(toggle.value, "On");
        let duration = rows.iter().find(|row| row.id == SettingsRowId::SmoothScrollMs).expect("the duration shows");
        assert_eq!(duration.value, "160 ms");

        let instant =
            context_full(UiStyle::Solid, TransparentBg::Off, false, OverlayCorner::TopRight, true, true, true, true, 0);
        let rows = model.rows("", &instant, Some(super::SettingsCategory::Behavior));
        let duration = rows.iter().find(|row| row.id == SettingsRowId::SmoothScrollMs).expect("zero stays visible");
        assert_eq!(duration.value, "Instant");

        let off = context_full(
            UiStyle::Solid,
            TransparentBg::Off,
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            false,
            160,
        );
        let rows = model.rows("", &off, Some(super::SettingsCategory::Behavior));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::SmoothScrollMs), "the toggle hides the duration");

        let adjustment =
            model.adjust(SettingsRowId::SmoothScrolling, SettingDirection::Next, &on).expect("the smooth toggle flips");
        assert_eq!(adjustment.change, ConfigChange::SmoothScrolling(false));
        let adjustment =
            model.adjust(SettingsRowId::SmoothScrollMs, SettingDirection::Next, &on).expect("the budget steps");
        assert_eq!(adjustment.change, ConfigChange::SmoothScrollMs(180));
    }

    #[test]
    fn every_category_has_at_least_one_visible_row() {
        let context = context(UiStyle::Solid);
        for category in SettingsModel::categories() {
            let rows = model().rows("", &context, Some(category));
            assert!(!rows.is_empty(), "{category:?} should not be an empty drawer");
        }
    }

    #[test]
    fn view_gates_swap_tile_rows_for_list_rows() {
        let grid = context(UiStyle::Solid);
        let rows = model().rows("", &grid, Some(super::SettingsCategory::FileView));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::TileWidth));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::ListRowHeight));

        let list = SettingsContext::new(
            UiStyle::Solid,
            TransparentBg::Off,
            ThumbnailFit::Fit,
            IconSettings::default(),
            BrowserLayout::default(),
            crate::config::SidebarSettings::default(),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::List,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default(),
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            160,
            NotificationSettings::default(),
            true,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        );
        let rows = model().rows("", &list, Some(super::SettingsCategory::FileView));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::TileWidth));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::ListRowHeight));
    }

    #[test]
    fn the_ellipsis_row_is_gated_by_the_wrap_mode() {
        let wrapped = SettingsContext::new(
            UiStyle::Solid,
            TransparentBg::Off,
            ThumbnailFit::Fit,
            IconSettings::default(),
            BrowserLayout::default().apply(LayoutChange::Wrap(WrapMode::Word)),
            crate::config::SidebarSettings::default(),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::Grid,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default(),
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            160,
            NotificationSettings::default(),
            true,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        );
        let rows = model().rows("", &wrapped, None);
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::TruncatePosition));

        let none = context(UiStyle::Solid);
        assert!(model().rows("", &none, None).iter().any(|row| row.id == SettingsRowId::TruncatePosition));
    }

    #[test]
    fn size_rows_step_and_wrap_within_their_ranges() {
        let model = model();
        let adjustment = model
            .adjust(SettingsRowId::TileWidth, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the tile width should adjust");
        assert_eq!(adjustment.change, ConfigChange::BrowserLayout(LayoutChange::TileWidth(21)));

        let max = SettingsContext::new(
            UiStyle::Solid,
            TransparentBg::Off,
            ThumbnailFit::Fit,
            IconSettings::default(),
            BrowserLayout::default().apply(LayoutChange::TileWidth(TILE_WIDTH_RANGE.1)),
            crate::config::SidebarSettings::default(),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::Grid,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default(),
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            160,
            NotificationSettings::default(),
            true,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        );
        let adjustment =
            model.adjust(SettingsRowId::TileWidth, SettingDirection::Next, &max).expect("the tile width should wrap");
        assert_eq!(adjustment.change, ConfigChange::BrowserLayout(LayoutChange::TileWidth(TILE_WIDTH_RANGE.0)));

        let adjustment = model
            .adjust(SettingsRowId::ListRowHeight, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the row height should wrap down");
        assert_eq!(
            adjustment.change,
            ConfigChange::BrowserLayout(LayoutChange::ListRowHeight(LIST_ROW_HEIGHT_RANGE.1))
        );
    }

    #[test]
    fn sidebar_and_double_click_rows_step_their_ranges() {
        let model = model();
        let adjustment = model
            .adjust(SettingsRowId::SidebarWidth, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the sidebar width should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarWidth(25));

        let adjustment = model
            .adjust(SettingsRowId::DoubleClickMs, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the double-click window should adjust");
        assert_eq!(adjustment.change, ConfigChange::DoubleClickMs(350));

        let adjustment = model
            .adjust(SettingsRowId::DoubleClickMs, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the window should step down");
        assert_eq!(adjustment.change, ConfigChange::DoubleClickMs(250));

        let adjustment = model
            .adjust(SettingsRowId::DragThresholdCells, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the drag threshold should step up");
        assert_eq!(adjustment.change, ConfigChange::DragThresholdCells(2));
        let adjustment = model
            .adjust(SettingsRowId::DragThresholdCells, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("a threshold at the bottom wraps to the top");
        assert_eq!(adjustment.change, ConfigChange::DragThresholdCells(crate::config::DRAG_THRESHOLD_CELLS_RANGE.1));

        let adjustment = model
            .adjust(SettingsRowId::LoadingDelayMs, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the loading delay should adjust");
        assert_eq!(adjustment.change, ConfigChange::LoadingDelayMs(200));
        let adjustment = model
            .adjust(SettingsRowId::LoadingDelayMs, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the delay should step down");
        assert_eq!(adjustment.change, ConfigChange::LoadingDelayMs(100));

        assert!(model.adjust(SettingsRowId::ResetDefaults, SettingDirection::Next, &context(UiStyle::Solid)).is_none());
    }

    #[test]
    fn status_gates_hide_dependents_and_their_rows_adjust() {
        let model = model();
        let base = context(UiStyle::Solid);
        let rows = model.rows("", &base, Some(super::SettingsCategory::StatusBar));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::StatusCount));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::StatusShowBreakdown));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::StatusSizeFormat));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::StatusTransientMs));

        let off = SettingsContext::new(
            UiStyle::Solid,
            TransparentBg::Off,
            ThumbnailFit::Fit,
            IconSettings::default(),
            BrowserLayout::default(),
            crate::config::SidebarSettings::default(),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::Grid,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default()
                .apply(&ConfigChange::StatusBarCount(crate::config::CountStyle::None))
                .apply(&ConfigChange::StatusBarShowSize(false))
                .apply(&ConfigChange::StatusBarTransient(false)),
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            160,
            NotificationSettings::default(),
            true,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        );
        let rows = model.rows("", &off, Some(super::SettingsCategory::StatusBar));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::StatusShowBreakdown));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::StatusSizeFormat));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::StatusTransientMs));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::StatusTransientNavigation));

        let adjustment =
            model.adjust(SettingsRowId::StatusEnabled, SettingDirection::Next, &base).expect("the toggle adjusts");
        assert_eq!(adjustment.change, ConfigChange::StatusBarEnabled(false));
        let adjustment =
            model.adjust(SettingsRowId::StatusAlign, SettingDirection::Next, &base).expect("the alignment cycles");
        assert_eq!(adjustment.change, ConfigChange::StatusBarAlign(crate::config::Alignment::Left));
        let adjustment =
            model.adjust(SettingsRowId::StatusCount, SettingDirection::Next, &base).expect("the count cycles");
        assert_eq!(adjustment.change, ConfigChange::StatusBarCount(crate::config::CountStyle::SelectedOfTotal));
        let adjustment =
            model.adjust(SettingsRowId::StatusPadding, SettingDirection::Next, &base).expect("the padding steps");
        assert_eq!(adjustment.change, ConfigChange::StatusBarPadding(2));
        let adjustment =
            model.adjust(SettingsRowId::StatusClick, SettingDirection::Previous, &base).expect("the click cycles");
        assert_eq!(adjustment.change, ConfigChange::StatusBarClick(crate::config::StatusClick::ClearSelection));
    }

    #[test]
    fn the_title_position_row_is_gated_by_section_titles() {
        let model = model();
        let off = context(UiStyle::Solid);
        let rows = model.rows("", &off, Some(super::SettingsCategory::Sidebar));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::TitlePosition), "hidden while titles are off");

        let on = SettingsContext::new(
            UiStyle::Solid,
            TransparentBg::Off,
            ThumbnailFit::Fit,
            IconSettings::default(),
            BrowserLayout::default(),
            crate::config::SidebarSettings::new(
                24,
                crate::config::SidebarTitle::Tfm,
                true,
                crate::config::TitlePosition::Left,
                crate::places::SectionVisibility::default(),
                true,
            ),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::Grid,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default(),
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            160,
            NotificationSettings::default(),
            true,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        );
        let rows = model.rows("", &on, Some(super::SettingsCategory::Sidebar));
        let row = rows.iter().find(|row| row.id == SettingsRowId::TitlePosition).expect("the row shows with titles on");
        assert_eq!(row.value, "Left");

        let adjustment =
            model.adjust(SettingsRowId::TitlePosition, SettingDirection::Next, &on).expect("the position should cycle");
        assert_eq!(adjustment.change, ConfigChange::SidebarTitlePosition(crate::config::TitlePosition::Middle));
        let adjustment = model
            .adjust(SettingsRowId::TitlePosition, SettingDirection::Previous, &on)
            .expect("the position should cycle back");
        assert_eq!(adjustment.change, ConfigChange::SidebarTitlePosition(crate::config::TitlePosition::Right));
    }

    #[test]
    fn the_sidebar_title_row_cycles_all_three_modes() {
        let model = model();
        let context = context(UiStyle::Solid);
        let rows = model.rows("", &context, Some(super::SettingsCategory::Sidebar));
        let row = rows.iter().find(|row| row.id == SettingsRowId::SidebarTitle).expect("the row exists");
        assert_eq!(row.value, "tfm");

        let adjustment = model
            .adjust(SettingsRowId::SidebarTitle, SettingDirection::Next, &context)
            .expect("the title should cycle");
        assert_eq!(adjustment.change, ConfigChange::SidebarTitle(crate::config::SidebarTitle::Files));
        let adjustment = model
            .adjust(SettingsRowId::SidebarTitle, SettingDirection::Previous, &context)
            .expect("the title should cycle back");
        assert_eq!(adjustment.change, ConfigChange::SidebarTitle(crate::config::SidebarTitle::None));
    }

    #[test]
    fn sidebar_toggle_rows_flip_their_flags() {
        let model = model();
        let context = context(UiStyle::Solid);

        let adjustment = model
            .adjust(SettingsRowId::SectionTitles, SettingDirection::Next, &context)
            .expect("the titles flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarSectionTitles(true));

        let adjustment = model
            .adjust(SettingsRowId::ShowUserDirs, SettingDirection::Next, &context)
            .expect("the user folders flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowUserDirs(false));

        let adjustment = model
            .adjust(SettingsRowId::ShowBookmarks, SettingDirection::Previous, &context)
            .expect("the bookmarks flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowBookmarks(false));

        let adjustment = model
            .adjust(SettingsRowId::ShowDevices, SettingDirection::Next, &context)
            .expect("the devices flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowDevices(false));

        let adjustment = model
            .adjust(SettingsRowId::ShowRecent, SettingDirection::Next, &context)
            .expect("the recent flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowRecent(false));
        let adjustment = model
            .adjust(SettingsRowId::ShowStarred, SettingDirection::Next, &context)
            .expect("the starred flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowStarred(false));
        let adjustment = model
            .adjust(SettingsRowId::ShowTrash, SettingDirection::Next, &context)
            .expect("the trash flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowTrash(false));
        let adjustment = model
            .adjust(SettingsRowId::SidebarFolderIcons, SettingDirection::Next, &context)
            .expect("the folder icons flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarFolderIcons(false));

        let rows = model.rows("", &context, Some(super::SettingsCategory::Sidebar));
        let titles = rows.iter().find(|row| row.id == SettingsRowId::SectionTitles).expect("the row exists");
        assert_eq!(titles.value, "Off");
        let devices = rows.iter().find(|row| row.id == SettingsRowId::ShowDevices).expect("the row exists");
        assert_eq!(devices.value, "On");
        let icons = rows.iter().find(|row| row.id == SettingsRowId::SidebarFolderIcons).expect("the row exists");
        assert_eq!(icons.value, "On");
    }

    #[test]
    fn the_file_view_folder_icon_row_shows_and_flips() {
        let model = model();
        let off = context(UiStyle::Solid);
        let rows = model.rows("", &off, Some(super::SettingsCategory::FileView));
        let row = rows.iter().find(|row| row.id == SettingsRowId::FolderIcons).expect("the row shows");
        assert_eq!(row.value, "On");

        let adjustment = model
            .adjust(SettingsRowId::FolderIcons, SettingDirection::Next, &off)
            .expect("the folder icons flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::FolderIcons(false));
    }

    #[test]
    fn terminal_rows_cycle_and_toggle() {
        let model = model();
        let context = context(UiStyle::Solid);
        let rows = model.rows("", &context, Some(super::SettingsCategory::Terminal));
        assert_eq!(rows.len(), 7, "the shell row is TOML-only");

        let height = model
            .adjust(SettingsRowId::Terminal(TerminalKey::Height), SettingDirection::Next, &context)
            .expect("the height row adjusts");
        assert_eq!(height.change, ConfigChange::TerminalHeight(13));

        let placement = model
            .adjust(SettingsRowId::Terminal(TerminalKey::InsideFileView), SettingDirection::Next, &context)
            .expect("the placement row adjusts");
        assert_eq!(placement.change, ConfigChange::TerminalInsideFileView(false));

        let keep = model
            .adjust(SettingsRowId::Terminal(TerminalKey::KeepOpenOnExit), SettingDirection::Next, &context)
            .expect("the keep row adjusts");
        assert_eq!(keep.change, ConfigChange::TerminalKeepOpenOnExit(true));

        let shell = model.adjust(SettingsRowId::Terminal(TerminalKey::Shell), SettingDirection::Next, &context);
        assert!(shell.is_none(), "the shell override has no GUI row");
    }

    #[test]
    fn wrap_and_ellipsis_rows_cycle_their_choices() {
        let model = model();
        let adjustment = model
            .adjust(SettingsRowId::Wrap, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the wrap mode should adjust");
        assert_eq!(adjustment.change, ConfigChange::BrowserLayout(LayoutChange::Wrap(WrapMode::Char)));

        let adjustment = model
            .adjust(SettingsRowId::TruncatePosition, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the ellipsis position should adjust");
        assert_eq!(adjustment.change, ConfigChange::BrowserLayout(LayoutChange::Truncate(TruncatePosition::Middle)));
    }

    #[test]
    fn rows_filter_by_label_help_and_current_value() {
        let model = model();

        assert_eq!(model.rows("theme", &context(UiStyle::Solid), None).len(), 3);
        assert_eq!(model.rows("terminal", &context(UiStyle::Solid), None).len(), 6);
        assert_eq!(model.rows("tokyo night", &context(UiStyle::Solid), None).len(), 1);
        assert_eq!(model.rows("transparency", &context(UiStyle::Solid), None).len(), 0);
        assert_eq!(model.rows("not a setting", &context(UiStyle::Solid), None).len(), 0);
    }

    #[test]
    fn match_ranges_are_case_insensitive_non_overlapping_and_boundary_safe() {
        assert_eq!(super::match_ranges("Theme Mode", "mode"), vec![6..10]);
        assert_eq!(super::match_ranges("Theme theme", "THEME"), vec![0..5, 6..11]);
        assert_eq!(super::match_ranges("aaaa", "aa"), vec![0..2, 2..4]);
        assert_eq!(super::match_ranges("中文 theme", "theme"), vec![7..12]);
        assert_eq!(super::match_ranges("Theme", "  "), Vec::<std::ops::Range<usize>>::new());
        assert_eq!(super::match_ranges("Theme", ""), Vec::<std::ops::Range<usize>>::new());
    }

    #[test]
    fn the_search_rows_toggle_their_flags() {
        let model = model();
        let context = context(UiStyle::Solid);
        let rows = model.rows("", &context, Some(super::SettingsCategory::FileView));
        let type_row = rows.iter().find(|row| row.id == SettingsRowId::TypeToSearch).expect("the type row shows");
        assert_eq!(type_row.value, "On");
        let arrow_row =
            rows.iter().find(|row| row.id == SettingsRowId::SearchArrowNavigation).expect("the search arrow row shows");
        assert_eq!(arrow_row.value, "On");
        let recursive_row =
            rows.iter().find(|row| row.id == SettingsRowId::RecursiveSearch).expect("the recursive row shows");
        assert_eq!(recursive_row.value, "Off");
        let highlight_row =
            rows.iter().find(|row| row.id == SettingsRowId::MatchHighlight).expect("the highlight row shows");
        assert_eq!(highlight_row.value, "On");
        let muted_row =
            rows.iter().find(|row| row.id == SettingsRowId::HiddenMuted).expect("the muted folder row shows");
        assert_eq!(muted_row.value, "On");

        let adjustment = model
            .adjust(SettingsRowId::TypeToSearch, SettingDirection::Next, &context)
            .expect("the type row should adjust");
        assert_eq!(adjustment.change, ConfigChange::TypeToSearch(false));
        let adjustment = model
            .adjust(SettingsRowId::SearchArrowNavigation, SettingDirection::Next, &context)
            .expect("the search arrow row should adjust");
        assert_eq!(adjustment.change, ConfigChange::SearchArrowNavigation(false));
        let adjustment = model
            .adjust(SettingsRowId::RecursiveSearch, SettingDirection::Next, &context)
            .expect("the recursive row should adjust");
        assert_eq!(adjustment.change, ConfigChange::RecursiveSearch(true));
        let adjustment = model
            .adjust(SettingsRowId::MatchHighlight, SettingDirection::Next, &context)
            .expect("the highlight row should adjust");
        assert_eq!(adjustment.change, ConfigChange::MatchHighlight(false));
        let adjustment = model
            .adjust(SettingsRowId::HiddenMuted, SettingDirection::Next, &context)
            .expect("the muted folder row should adjust");
        assert_eq!(adjustment.change, ConfigChange::HiddenMuted(false));

        let mut no_type_search = context;
        no_type_search.type_to_search = false;
        let rows = model.rows("", &no_type_search, Some(super::SettingsCategory::FileView));
        assert!(
            !rows.iter().any(|row| row.id == SettingsRowId::SearchArrowNavigation),
            "turning type-to-search off hides the arrow row"
        );
    }

    #[test]
    fn theme_choices_wrap_through_system_and_the_catalog() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::ThemeName, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the theme should adjust");
        assert_eq!(adjustment.settings.name().as_str(), "system");
        assert!(matches!(
            adjustment.change,
            ConfigChange::ThemeName(name) if name.as_str() == "system"
        ));

        let adjustment = model
            .adjust(SettingsRowId::ThemeName, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the theme should adjust");
        assert_eq!(adjustment.settings.name().as_str(), "opencode");
    }

    #[test]
    fn mode_choices_use_system_dark_light_order() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::ThemeMode, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the mode should adjust");
        assert_eq!(adjustment.settings.mode(), ThemeMode::System);

        let adjustment = model
            .adjust(SettingsRowId::ThemeMode, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the mode should adjust");
        assert_eq!(adjustment.settings.mode(), ThemeMode::Light);
    }

    #[test]
    fn adjustment_keeps_the_other_theme_values() {
        let settings = ThemeSettings::new(
            ThemeName::parse("github").expect("the built-in theme should parse"),
            ThemeMode::Light,
            ThemeOverrides::default(),
        );
        let model = SettingsModel::new(settings);

        let adjustment = model
            .adjust(SettingsRowId::ThemeName, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the theme should adjust");

        assert_eq!(adjustment.settings.name().as_str(), "gruvbox");
        assert_eq!(adjustment.settings.mode(), ThemeMode::Light);
    }

    #[test]
    fn ui_style_choices_wrap_in_solid_outline_order() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::UiStyle, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the UI style should adjust");
        assert_eq!(adjustment.change, ConfigChange::UiStyle(UiStyle::Outline));

        let outline = SettingsModel::new(ThemeSettings::default());
        let adjustment = outline
            .adjust(SettingsRowId::UiStyle, SettingDirection::Next, &context(UiStyle::Outline))
            .expect("the UI style should adjust");
        assert_eq!(adjustment.change, ConfigChange::UiStyle(UiStyle::Solid));
    }

    #[test]
    fn transparent_bg_choices_wrap_in_off_force_order() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::TransparentBg, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the background mode should adjust");
        assert_eq!(adjustment.change, ConfigChange::TransparentBg(TransparentBg::Force));

        let adjustment = model
            .adjust(
                SettingsRowId::TransparentBg,
                SettingDirection::Next,
                &context_with_bg(UiStyle::Solid, TransparentBg::Force),
            )
            .expect("the background mode should wrap");
        assert_eq!(adjustment.change, ConfigChange::TransparentBg(TransparentBg::Off));

        let adjustment = model
            .adjust(SettingsRowId::TransparentBg, SettingDirection::Previous, &context(UiStyle::Solid))
            .expect("the background mode should wrap down");
        assert_eq!(adjustment.change, ConfigChange::TransparentBg(TransparentBg::Force));

        let rows = model.rows("", &context(UiStyle::Solid), Some(super::SettingsCategory::Appearance));
        let row = rows.iter().find(|row| row.id == SettingsRowId::TransparentBg).expect("the row should exist");
        assert_eq!(row.label, "Transparent background");
        assert_eq!(row.value, "Off");
        let forced = model.rows("", &context_with_bg(UiStyle::Solid, TransparentBg::Force), None);
        let row = forced.iter().find(|row| row.id == SettingsRowId::TransparentBg).expect("the row should exist");
        assert_eq!(row.value, "Force");
    }

    #[test]
    fn icon_mode_choices_wrap_in_raster_blocks_glyph_order() {
        let model = model();
        let context =
            |mode| SettingsContext { icons: IconSettings::default().with_mode(mode), ..context(UiStyle::Solid) };

        let adjustment = model
            .adjust(SettingsRowId::IconMode, SettingDirection::Next, &context(IconMode::Raster))
            .expect("the raster mode should advance");
        assert_eq!(adjustment.change, ConfigChange::IconMode(IconMode::Blocks));

        let adjustment = model
            .adjust(SettingsRowId::IconMode, SettingDirection::Next, &context(IconMode::Blocks))
            .expect("the blocks mode should advance");
        assert_eq!(adjustment.change, ConfigChange::IconMode(IconMode::Glyph));

        let adjustment = model
            .adjust(SettingsRowId::IconMode, SettingDirection::Next, &context(IconMode::Glyph))
            .expect("the glyph mode should wrap");
        assert_eq!(adjustment.change, ConfigChange::IconMode(IconMode::Raster));

        let adjustment = model
            .adjust(SettingsRowId::IconMode, SettingDirection::Previous, &context(IconMode::Raster))
            .expect("the raster mode should wrap back");
        assert_eq!(adjustment.change, ConfigChange::IconMode(IconMode::Glyph));

        let rows = model.rows("", &context(IconMode::Blocks), None);
        let row = rows.iter().find(|row| row.id == SettingsRowId::IconMode).expect("the row should exist");
        assert_eq!(row.value, "Blocks");
    }

    #[test]
    fn icon_choices_use_the_documented_orders() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::IconStyle, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the icon style should adjust");
        assert_eq!(adjustment.change, ConfigChange::IconStyle(IconStyle::Outline));

        let forced = SettingsContext::new(
            UiStyle::Solid,
            TransparentBg::Off,
            ThumbnailFit::Fit,
            IconSettings::default().with_style(IconStyle::Filled).with_mode(IconMode::Glyph),
            BrowserLayout::default(),
            crate::config::SidebarSettings::default(),
            crate::config::DOUBLE_CLICK_MS_DEFAULT,
            crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            crate::config::LOADING_DELAY_MS_DEFAULT,
            crate::config::WHEEL_STEP_DEFAULT,
            crate::config::BrowserView::Grid,
            crate::config::TerminalSettings::default(),
            crate::config::PREVIEW_WIDTH_DEFAULT,
            false,
            WrapMode::None,
            true,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            true,
            true,
            true,
            false,
            true,
            true,
            true,
            crate::config::StatusBarSettings::default(),
            false,
            OverlayCorner::TopRight,
            true,
            true,
            true,
            160,
            NotificationSettings::default(),
            true,
            25,
            crate::thumbs::CacheMode::Disk,
            KeyConfig::default(),
            crate::config::ContextMenuSettings::default(),
            crate::thumbs::CacheMode::Disk,
        );
        let adjustment = model
            .adjust(SettingsRowId::IconMode, SettingDirection::Next, &forced)
            .expect("the icon mode should adjust");
        assert_eq!(adjustment.change, ConfigChange::IconMode(IconMode::Raster));
    }

    #[test]
    fn preview_tree_rows_toggle_and_cycle() {
        let model = model();
        let base = context(UiStyle::Solid);

        let adjustment = model
            .adjust(SettingsRowId::PreviewFolderSummary, SettingDirection::Next, &base)
            .expect("the summary flips");
        assert_eq!(adjustment.change, ConfigChange::PreviewFolderSummary(true));
        let adjustment =
            model.adjust(SettingsRowId::PreviewFolderIcons, SettingDirection::Next, &base).expect("the icons flip");
        assert_eq!(adjustment.change, ConfigChange::PreviewFolderIcons(false));

        let adjustment = model
            .adjust(SettingsRowId::PreviewTreeStyle, SettingDirection::Next, &base)
            .expect("the tree style cycles");
        assert_eq!(adjustment.change, ConfigChange::PreviewTreeStyle(crate::config::preview::TreeStyle::Rounded));
        let adjustment = model
            .adjust(SettingsRowId::PreviewTreeStyle, SettingDirection::Previous, &base)
            .expect("the tree style cycles back");
        assert_eq!(adjustment.change, ConfigChange::PreviewTreeStyle(crate::config::preview::TreeStyle::Ascii));

        let rows = model.rows("", &base, Some(super::SettingsCategory::Preview));
        let summary = rows.iter().find(|row| row.id == SettingsRowId::PreviewFolderSummary).expect("the row shows");
        assert_eq!(summary.value, "Off");
        let tree = rows.iter().find(|row| row.id == SettingsRowId::PreviewTreeStyle).expect("the row shows");
        assert_eq!(tree.value, "Line");
        let icons = rows.iter().find(|row| row.id == SettingsRowId::PreviewFolderIcons).expect("the row shows");
        assert_eq!(icons.value, "On");
    }
}

#[cfg(test)]
mod notification_tests {
    use super::tests::context_full;
    use crate::config::settings::{SettingDirection, SettingsModel, SettingsRowId};
    use crate::config::writer::ConfigChange;
    use crate::theme::ThemeSettings;

    #[test]
    fn the_notification_rows_render_and_adjust() {
        let context = context_full(
            crate::config::UiStyle::Solid,
            crate::config::TransparentBg::Off,
            false,
            crate::config::OverlayCorner::TopRight,
            true,
            true,
            true,
            false,
            160,
        );
        let model = SettingsModel::new(ThemeSettings::default());
        let rows = model.rows("", &context, Some(crate::config::schema::SettingsCategory::Behavior));
        let duration = rows.iter().find(|row| row.id == SettingsRowId::NotificationDurationMs).expect("duration");
        assert_eq!(duration.value, "3000 ms");
        let desktop = rows.iter().find(|row| row.id == SettingsRowId::NotificationDesktop).expect("desktop");
        assert_eq!(desktop.value, "Auto");
        let animation = rows.iter().find(|row| row.id == SettingsRowId::NotificationAnimation).expect("animation");
        assert_eq!(animation.value, "On");

        let change = model
            .adjust(SettingsRowId::NotificationDurationMs, SettingDirection::Next, &context)
            .expect("duration adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationDurationMs(3250));
        let change = model
            .adjust(SettingsRowId::NotificationDesktop, SettingDirection::Next, &context)
            .expect("desktop adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationDesktop(crate::config::DesktopNoticePolicy::Always));
        let change = model
            .adjust(SettingsRowId::NotificationAnimation, SettingDirection::Next, &context)
            .expect("animation adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationAnimation(false));
    }
}
