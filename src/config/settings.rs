//! The pure Settings model used by the floating Settings panel.

use super::advanced::OverlayCorner;
use super::notification::NotificationSettings;
use super::schema::{SettingSpec, SettingsCategory, visible_specs};
use super::settings::labels::{next_index, row_matches};
use super::status_bar::StatusBarSettings;
use super::ui::{TransparentBg, UiStyle};
use super::writer::ConfigChange;
use crate::browser::geometry::{BrowserLayout, WrapMode};
use crate::config::{TerminalSettings, ThumbnailFit};
use crate::icons::{IconMode, IconSettings, IconStyle};
use crate::keys::action::Action;
use crate::keys::config::KeyConfig;
use crate::keys::presets::KeymapPreset;
use crate::theme::{ThemeMode, ThemeName, ThemeSettings, builtin_themes};

mod actions;
mod gate;
mod labels;
mod layout;
mod performance;
mod row;
mod rows;
mod sidebar;
mod status;
mod terminal;

pub(crate) use labels::match_ranges;
pub(crate) use row::{SettingsAdjustment, SettingsRow};
pub(crate) use rows::SettingsRowId;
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
            /// The running modal-scrim settings.
            scrim: crate::config::ScrimSettings,
            /// Whether the tab strip is forced visible.
            tab_bar: bool,
            /// Whether two file panes are shown.
            dual_pane: bool,
            /// Whether the last session is restored on startup.
            restore_session: bool,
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
                Self {
                    $($field,)*
                    archive_index_cache: crate::config::ARCHIVE_INDEX_CACHE_DEFAULT,
                    scrim: crate::config::ScrimSettings::default(),
                    tab_bar: false,
                    dual_pane: false,
                    restore_session: false,
                }
            }

            /// Carry the running archive index cache mode into this snapshot.
            #[must_use]
            pub(crate) fn with_archive_index_cache(mut self, mode: crate::thumbs::CacheMode) -> Self {
                self.archive_index_cache = mode;
                self
            }

            /// Carry the running modal-scrim settings into this snapshot.
            #[must_use]
            pub(crate) fn with_scrim(mut self, scrim: crate::config::ScrimSettings) -> Self {
                self.scrim = scrim;
                self
            }

            /// Carry the running tab-strip setting into this snapshot.
            #[must_use]
            pub(crate) fn with_tab_bar(mut self, tab_bar: bool) -> Self {
                self.tab_bar = tab_bar;
                self
            }

            /// Carry the running dual-pane setting into this snapshot.
            #[must_use]
            pub(crate) fn with_dual_pane(mut self, dual_pane: bool) -> Self {
                self.dual_pane = dual_pane;
                self
            }

            /// Carry the running session-restore setting into this snapshot.
            #[must_use]
            pub(crate) fn with_restore_session(mut self, restore_session: bool) -> Self {
                self.restore_session = restore_session;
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
    /// How a Markdown preview is mounted.
    preview_markdown_style: crate::config::preview::MarkdownStyle,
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
    /// Whether folder tree branch connectors take their entry's color.
    preview_tree_connector_color: bool,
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
        scrim: crate::config::ScrimSettings,
        tab_bar: bool,
        dual_pane: bool,
        restore_session: bool,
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

    /// Whether folder tree branch connectors take their entry's color.
    #[must_use]
    pub(crate) const fn preview_tree_connector_color(&self) -> bool {
        self.preview_tree_connector_color
    }

    /// Whether folder preview entries show their icon.
    #[must_use]
    pub(crate) const fn preview_folder_icons(&self) -> bool {
        self.preview_folder_icons
    }

    /// How a Markdown preview is mounted.
    #[must_use]
    pub(crate) const fn preview_markdown_style(&self) -> crate::config::preview::MarkdownStyle {
        self.preview_markdown_style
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

    /// The current validated theme settings.
    pub(crate) const fn theme_settings(&self) -> &ThemeSettings {
        &self.settings
    }

    /// Replace the current validated theme settings.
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
                let next_index = next_index(current_index, choices.len(), direction)?;
                let next_name = choices.get(next_index)?.clone();
                let name = ThemeName::parse(&next_name).ok()?;
                let settings = ThemeSettings::new(name, self.settings.mode(), self.settings.overrides().clone());
                let change = ConfigChange::ThemeName(settings.name().clone());
                Some(SettingsAdjustment { settings, change })
            }
            SettingsRowId::ThemeMode => {
                let choices = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light];
                let current_index = choices.iter().position(|choice| *choice == self.settings.mode())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let mode = *choices.get(next_index)?;
                let settings =
                    ThemeSettings::new(self.settings.name().clone(), mode, self.settings.overrides().clone());
                Some(SettingsAdjustment { settings, change: ConfigChange::ThemeMode(mode) })
            }
            SettingsRowId::UiStyle => {
                let choices = [UiStyle::Solid, UiStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.ui_style)?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::UiStyle(style) })
            }
            SettingsRowId::TransparentBg => {
                let choices = [TransparentBg::Off, TransparentBg::Force];
                let current_index = choices.iter().position(|choice| *choice == context.transparent_bg)?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::TransparentBg(mode) })
            }
            SettingsRowId::ScrimStyle => {
                use crate::config::ScrimStyle;
                let choices = [ScrimStyle::Fill, ScrimStyle::Dim, ScrimStyle::None];
                let current_index = choices.iter().position(|choice| *choice == context.scrim().style())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::ScrimStyle(style) })
            }
            SettingsRowId::ScrimStrength => Some(size_adjustment(
                self,
                u16::from(context.scrim().strength()),
                crate::config::SCRIM_STRENGTH_RANGE,
                5,
                direction,
                scrim_strength_change,
            )),
            SettingsRowId::IconStyle => {
                let choices = [IconStyle::Filled, IconStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.icons.style())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconStyle(style) })
            }
            SettingsRowId::ThumbnailFit => {
                let choices = [ThumbnailFit::Fit, ThumbnailFit::Crop, ThumbnailFit::Stretch];
                let current_index = choices.iter().position(|choice| *choice == context.thumbnail_fit())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let fit = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::ThumbnailFit(fit) })
            }
            SettingsRowId::IconMode => {
                let choices = [IconMode::Raster, IconMode::Blocks, IconMode::Glyph];
                let current_index = choices.iter().position(|choice| *choice == context.icons.mode())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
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
            | SettingsRowId::PreviewMarkdownStyle
            | SettingsRowId::PreviewInfo
            | SettingsRowId::PreviewInfoDetails
            | SettingsRowId::PreviewDivider
            | SettingsRowId::PreviewFolderStyle
            | SettingsRowId::PreviewFolderSummary
            | SettingsRowId::PreviewTreeStyle
            | SettingsRowId::PreviewTreeConnectorColor
            | SettingsRowId::PreviewFolderIcons
            | SettingsRowId::TypeToSearch
            | SettingsRowId::SearchArrowNavigation
            | SettingsRowId::RecursiveSearch
            | SettingsRowId::MatchHighlight
            | SettingsRowId::HiddenMuted
            | SettingsRowId::FolderIcons
            | SettingsRowId::TabBar
            | SettingsRowId::DualPane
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
            SettingsRowId::RestoreSession => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::RestoreSession(!context.restore_session()),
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
            SettingsRowId::NotificationVerbosity => choice_adjustment(
                self,
                &[
                    super::notification::NotificationVerbosity::All,
                    super::notification::NotificationVerbosity::Results,
                    super::notification::NotificationVerbosity::Errors,
                ],
                context.notifications().verbosity(),
                direction,
                ConfigChange::NotificationVerbosity,
            ),
            SettingsRowId::NotificationDesktop => {
                let choices = [
                    super::notification::DesktopNoticePolicy::Auto,
                    super::notification::DesktopNoticePolicy::Always,
                    super::notification::DesktopNoticePolicy::Off,
                ];
                let current_index = choices.iter().position(|choice| *choice == context.notifications().desktop())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let policy = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::NotificationDesktop(policy),
                })
            }
            SettingsRowId::NotificationPosition => choice_adjustment(
                self,
                &[
                    super::notification::ToastPosition::TopRight,
                    super::notification::ToastPosition::TopLeft,
                    super::notification::ToastPosition::BottomRight,
                    super::notification::ToastPosition::BottomLeft,
                ],
                context.notifications().position(),
                direction,
                ConfigChange::NotificationPosition,
            ),
            SettingsRowId::NotificationBarStyle => choice_adjustment(
                self,
                &[
                    super::notification::BarStyle::Blocks,
                    super::notification::BarStyle::Brackets,
                    super::notification::BarStyle::Pipes,
                    super::notification::BarStyle::Diamonds,
                    super::notification::BarStyle::Chevrons,
                ],
                context.notifications().bar_style(),
                direction,
                ConfigChange::NotificationBarStyle,
            ),
            SettingsRowId::NotificationShowIcons => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::NotificationShowIcons(!context.notifications().show_icons()),
            }),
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
                let next_index = next_index(current_index, choices.len(), direction)?;
                let preset = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::KeymapPreset(preset) })
            }
            // Reset and clear run through activation; binding rows are remapped
            // through key capture, not cycled.
            SettingsRowId::ResetDefaults | SettingsRowId::ClearCache | SettingsRowId::Binding(_) => None,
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
    let next_index = next_index(current_index, choices.len(), direction)?;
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

/// The bounded strength change for one stepped scrim row.
fn scrim_strength_change(value: u16) -> ConfigChange {
    ConfigChange::ScrimStrength(u8::try_from(value).unwrap_or(crate::config::SCRIM_STRENGTH_DEFAULT))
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
    use crate::config::advanced::OverlayCorner;
    use crate::config::schema::TerminalKey;
    use crate::config::ui::{TransparentBg, UiStyle};
    use crate::config::writer::ConfigChange;
    use crate::config::{NotificationSettings, ThumbnailFit};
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
    #[allow(clippy::too_many_lines, reason = "one exhaustive assertion over the visible row order")]
    fn only_the_implemented_rows_are_visible() {
        let rows = model().rows("", &context(UiStyle::Solid), None);

        assert_eq!(rows.len(), 174);
        assert_eq!(rows[0].id, SettingsRowId::ThemeName);
        assert_eq!(rows[1].id, SettingsRowId::ThemeMode);
        assert_eq!(rows[2].id, SettingsRowId::UiStyle);
        assert_eq!(rows[3].id, SettingsRowId::TransparentBg);
        assert_eq!(rows[4].id, SettingsRowId::IconStyle);
        assert_eq!(rows[5].id, SettingsRowId::IconMode);
        assert_eq!(rows[6].id, SettingsRowId::ScrimStyle);
        assert_eq!(rows[7].id, SettingsRowId::ScrimStrength);
        assert_eq!(rows[8].id, SettingsRowId::Wrap);
        assert_eq!(rows[9].id, SettingsRowId::TruncatePosition);
        assert_eq!(rows[10].id, SettingsRowId::TileWidth);
        assert_eq!(rows[11].id, SettingsRowId::TileHeight);
        assert_eq!(rows[12].id, SettingsRowId::Gap);
        assert_eq!(rows[13].id, SettingsRowId::IconSize);
        assert_eq!(rows[14].id, SettingsRowId::ThumbnailFit);
        assert_eq!(rows[15].id, SettingsRowId::TypeToSearch);
        assert_eq!(rows[16].id, SettingsRowId::SearchArrowNavigation);
        assert_eq!(rows[17].id, SettingsRowId::RecursiveSearch);
        assert_eq!(rows[18].id, SettingsRowId::MatchHighlight);
        assert_eq!(rows[19].id, SettingsRowId::HiddenMuted);
        assert_eq!(rows[20].id, SettingsRowId::FolderIcons);
        assert_eq!(rows[22].id, SettingsRowId::DualPane);
        assert_eq!(rows[23].id, SettingsRowId::SidebarWidth);
        assert_eq!(rows[24].id, SettingsRowId::SectionTitles);
        assert_eq!(rows[25].id, SettingsRowId::SidebarTitle);
        assert_eq!(rows[26].id, SettingsRowId::SidebarFolderIcons);
        assert_eq!(rows[27].id, SettingsRowId::ShowRecent);
        assert_eq!(rows[28].id, SettingsRowId::ShowStarred);
        assert_eq!(rows[29].id, SettingsRowId::ShowTrash);
        assert_eq!(rows[30].id, SettingsRowId::ShowUserDirs);
        assert_eq!(rows[31].id, SettingsRowId::ShowBookmarks);
        assert_eq!(rows[32].id, SettingsRowId::ShowDevices);
        assert_eq!(rows[33].id, SettingsRowId::PreviewWidth);
        assert_eq!(rows[34].id, SettingsRowId::PreviewEnabled);
        assert_eq!(rows[35].id, SettingsRowId::PreviewWrap);
        assert_eq!(rows[36].id, SettingsRowId::PreviewLineNumbers);
        assert_eq!(rows[37].id, SettingsRowId::PreviewMarkdownStyle);
        assert_eq!(rows[38].id, SettingsRowId::PreviewInfo);
        assert_eq!(rows[39].id, SettingsRowId::PreviewInfoDetails);
        assert_eq!(rows[40].id, SettingsRowId::PreviewDivider);
        assert_eq!(rows[41].id, SettingsRowId::PreviewFolderStyle);
        assert_eq!(rows[42].id, SettingsRowId::PreviewFolderSummary);
        assert_eq!(rows[43].id, SettingsRowId::PreviewTreeStyle);
        assert_eq!(rows[44].id, SettingsRowId::PreviewTreeConnectorColor);
        assert_eq!(rows[45].id, SettingsRowId::PreviewFolderIcons);
        assert_eq!(rows[46].id, SettingsRowId::Terminal(TerminalKey::Height));
        assert_eq!(rows[47].id, SettingsRowId::Terminal(TerminalKey::InsideFileView));
        assert_eq!(rows[48].id, SettingsRowId::Terminal(TerminalKey::ScrollbackMb));
        assert_eq!(rows[49].id, SettingsRowId::Terminal(TerminalKey::ThemeSync));
        assert_eq!(rows[50].id, SettingsRowId::Terminal(TerminalKey::KeepOpenOnExit));
        assert_eq!(rows[51].id, SettingsRowId::Terminal(TerminalKey::PasteOnDrop));
        assert_eq!(rows[52].id, SettingsRowId::Terminal(TerminalKey::OpenAtHome));
        assert_eq!(rows[53].id, SettingsRowId::StatusEnabled);
        assert_eq!(rows[54].id, SettingsRowId::StatusAlign);
        assert_eq!(rows[55].id, SettingsRowId::StatusPadding);
        assert_eq!(rows[56].id, SettingsRowId::StatusSurface);
        assert_eq!(rows[57].id, SettingsRowId::StatusCount);
        assert_eq!(rows[58].id, SettingsRowId::StatusShowSize);
        assert_eq!(rows[59].id, SettingsRowId::StatusSizeFormat);
        assert_eq!(rows[60].id, SettingsRowId::StatusShowHidden);
        assert_eq!(rows[61].id, SettingsRowId::StatusShowBreakdown);
        assert_eq!(rows[62].id, SettingsRowId::StatusShowSort);
        assert_eq!(rows[63].id, SettingsRowId::StatusShowView);
        assert_eq!(rows[64].id, SettingsRowId::StatusClick);
        assert_eq!(rows[65].id, SettingsRowId::StatusPosition);
        assert_eq!(rows[66].id, SettingsRowId::StatusTransient);
        assert_eq!(rows[67].id, SettingsRowId::StatusTransientMs);
        assert_eq!(rows[68].id, SettingsRowId::StatusTransientNavigation);
        assert_eq!(rows[69].id, SettingsRowId::DoubleClickMs);
        assert_eq!(rows[70].id, SettingsRowId::DragThresholdCells);
        assert_eq!(rows[71].id, SettingsRowId::LoadingDelayMs);
        assert_eq!(rows[72].id, SettingsRowId::WheelStep);
        assert_eq!(rows[73].id, SettingsRowId::SmoothScrolling);
        assert_eq!(rows[74].id, SettingsRowId::SmoothScrollMs);
        assert_eq!(rows[76].id, SettingsRowId::NotificationDurationMs);
        assert_eq!(rows[77].id, SettingsRowId::NotificationVerbosity);
        assert_eq!(rows[78].id, SettingsRowId::NotificationDesktop);
        assert_eq!(rows[79].id, SettingsRowId::NotificationPosition);
        assert_eq!(rows[80].id, SettingsRowId::NotificationBarStyle);
        assert_eq!(rows[81].id, SettingsRowId::NotificationShowIcons);
        assert_eq!(rows[82].id, SettingsRowId::NotificationAnimation);
        assert_eq!(rows[83].id, SettingsRowId::KeymapPreset);
        assert_eq!(rows[84].id, SettingsRowId::ContextEnabled);
        assert_eq!(rows[85].id, SettingsRowId::ContextShowIcons);
        assert_eq!(rows[86].id, SettingsRowId::ContextShowShortcuts);
        assert_eq!(rows[87].id, SettingsRowId::ContextLabelCounts);
        assert_eq!(rows[88].id, SettingsRowId::ContextShowHeader);
        assert_eq!(rows[89].id, SettingsRowId::ContextShowCustomizeRow);
        assert_eq!(rows[90].id, SettingsRowId::ContextTypeAhead);
        assert_eq!(rows[91].id, SettingsRowId::ContextAnimateReorder);
        assert_eq!(rows[92].id, SettingsRowId::ContextReorderMs);
        assert_eq!(rows[93].id, SettingsRowId::WindowedRendering);
        assert_eq!(rows[94].id, SettingsRowId::StreamedLoading);
        assert_eq!(rows[95].id, SettingsRowId::Thumbnails);
        assert_eq!(rows[96].id, SettingsRowId::ThumbnailFileCap);
        assert_eq!(rows[97].id, SettingsRowId::ThumbnailCache);
        assert_eq!(rows[98].id, SettingsRowId::IconCache);
        assert_eq!(rows[99].id, SettingsRowId::ArchiveIndexCache);
        assert_eq!(rows[100].id, SettingsRowId::DebugOverlay);
        assert!(matches!(rows[101].id, SettingsRowId::Binding(_)));
        assert_eq!(rows[172].id, SettingsRowId::ClearCache);
        assert_eq!(rows[173].id, SettingsRowId::ResetDefaults);
        assert!(rows.iter().all(|row| row.label != "bg"));
        let keys = model().rows("", &context(UiStyle::Solid), Some(super::SettingsCategory::Keys));
        assert_eq!(keys.len(), 72);
        assert_eq!(keys[0].id, SettingsRowId::KeymapPreset);
    }

    #[test]
    fn every_gate_names_a_key_the_live_context_can_render() {
        let context = context(UiStyle::Solid);
        for spec in crate::config::schema::specs() {
            let Some(gate) = spec.gate else {
                continue;
            };
            assert!(
                super::gate::value_text(gate.key, &context).is_some(),
                "{:?} gates on {:?}, which renders no value, so it could never open",
                spec.key,
                gate.key
            );
        }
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
    fn the_scrim_rows_cycle_and_the_strength_row_closes_on_none() {
        use crate::config::{ScrimSettings, ScrimStyle};

        let model = model();
        let adjustment = model
            .adjust(SettingsRowId::ScrimStyle, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the scrim style should adjust");
        assert_eq!(adjustment.change, ConfigChange::ScrimStyle(ScrimStyle::Dim));

        let adjustment = model
            .adjust(SettingsRowId::ScrimStrength, SettingDirection::Next, &context(UiStyle::Solid))
            .expect("the scrim strength should step");
        assert_eq!(adjustment.change, ConfigChange::ScrimStrength(55));

        let none = SettingsContext { scrim: ScrimSettings::new(ScrimStyle::None, 35), ..context(UiStyle::Solid) };
        let rows = model.rows("", &none, Some(super::SettingsCategory::Appearance));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::ScrimStrength), "none hides the strength row");
        assert!(rows.iter().any(|row| row.id == SettingsRowId::ScrimStyle), "the style row stays");

        let dim = SettingsContext { scrim: ScrimSettings::new(ScrimStyle::Dim, 40), ..context(UiStyle::Solid) };
        let rows = model.rows("", &dim, Some(super::SettingsCategory::Appearance));
        let row = rows.iter().find(|row| row.id == SettingsRowId::ScrimStrength).expect("dim keeps the strength row");
        assert_eq!(row.value, "40%");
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
            crate::config::preview::MarkdownStyle::Rendered,
            crate::config::preview::InfoMode::Name,
            false,
            true,
            crate::config::preview::FolderStyle::Tree,
            false,
            crate::config::preview::TreeStyle::Line,
            false,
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
            .adjust(SettingsRowId::PreviewTreeConnectorColor, SettingDirection::Next, &base)
            .expect("the connector color flips");
        assert_eq!(adjustment.change, ConfigChange::PreviewTreeConnectorColor(true));

        let adjustment = model
            .adjust(SettingsRowId::PreviewTreeStyle, SettingDirection::Next, &base)
            .expect("the tree style cycles");
        assert_eq!(adjustment.change, ConfigChange::PreviewTreeStyle(crate::config::preview::TreeStyle::Rounded));
        let adjustment = model
            .adjust(SettingsRowId::PreviewTreeStyle, SettingDirection::Previous, &base)
            .expect("the tree style cycles back");
        assert_eq!(adjustment.change, ConfigChange::PreviewTreeStyle(crate::config::preview::TreeStyle::Ascii));

        let adjustment = model
            .adjust(SettingsRowId::PreviewMarkdownStyle, SettingDirection::Next, &base)
            .expect("the Markdown style cycles");
        assert_eq!(
            adjustment.change,
            ConfigChange::PreviewMarkdownStyle(crate::config::preview::MarkdownStyle::Source)
        );

        let rows = model.rows("", &base, Some(super::SettingsCategory::Preview));
        let markdown = rows.iter().find(|row| row.id == SettingsRowId::PreviewMarkdownStyle).expect("the row shows");
        assert_eq!(markdown.value, "Rendered");
        let summary = rows.iter().find(|row| row.id == SettingsRowId::PreviewFolderSummary).expect("the row shows");
        assert_eq!(summary.value, "Off");
        let tree = rows.iter().find(|row| row.id == SettingsRowId::PreviewTreeStyle).expect("the row shows");
        assert_eq!(tree.value, "Line");
        let connector =
            rows.iter().find(|row| row.id == SettingsRowId::PreviewTreeConnectorColor).expect("the row shows");
        assert_eq!(connector.value, "Off");
        let icons = rows.iter().find(|row| row.id == SettingsRowId::PreviewFolderIcons).expect("the row shows");
        assert_eq!(icons.value, "On");
    }
}

#[cfg(test)]
mod notification_tests {
    use super::tests::context_full;
    use crate::config::schema::SettingsCategory;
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
        let rows = model.rows("", &context, Some(SettingsCategory::Notifications));
        assert_eq!(rows.len(), 7, "every notification row lives in its own category");
        let duration = rows.iter().find(|row| row.id == SettingsRowId::NotificationDurationMs).expect("duration");
        assert_eq!(duration.value, "3000 ms");
        let verbosity = rows.iter().find(|row| row.id == SettingsRowId::NotificationVerbosity).expect("verbosity");
        assert_eq!(verbosity.value, "All");
        let desktop = rows.iter().find(|row| row.id == SettingsRowId::NotificationDesktop).expect("desktop");
        assert_eq!(desktop.value, "Auto");
        assert_eq!(desktop.label, "Desktop notices");
        let position = rows.iter().find(|row| row.id == SettingsRowId::NotificationPosition).expect("position");
        assert_eq!(position.value, "Top right");
        let bar = rows.iter().find(|row| row.id == SettingsRowId::NotificationBarStyle).expect("bar style");
        assert_eq!(bar.value, "Blocks");
        let icons = rows.iter().find(|row| row.id == SettingsRowId::NotificationShowIcons).expect("show icons");
        assert_eq!(icons.value, "Off");
        let animation = rows.iter().find(|row| row.id == SettingsRowId::NotificationAnimation).expect("animation");
        assert_eq!(animation.value, "On");

        let change = model
            .adjust(SettingsRowId::NotificationDurationMs, SettingDirection::Next, &context)
            .expect("duration adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationDurationMs(3250));
        let change = model
            .adjust(SettingsRowId::NotificationVerbosity, SettingDirection::Next, &context)
            .expect("verbosity adjusts")
            .change;
        assert_eq!(
            change,
            ConfigChange::NotificationVerbosity(crate::config::notification::NotificationVerbosity::Results)
        );
        let change = model
            .adjust(SettingsRowId::NotificationDesktop, SettingDirection::Next, &context)
            .expect("desktop adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationDesktop(crate::config::DesktopNoticePolicy::Always));
        let change = model
            .adjust(SettingsRowId::NotificationPosition, SettingDirection::Next, &context)
            .expect("position adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationPosition(crate::config::notification::ToastPosition::TopLeft));
        let change = model
            .adjust(SettingsRowId::NotificationBarStyle, SettingDirection::Next, &context)
            .expect("bar style adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationBarStyle(crate::config::notification::BarStyle::Brackets));
        let change = model
            .adjust(SettingsRowId::NotificationShowIcons, SettingDirection::Next, &context)
            .expect("show icons adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationShowIcons(true));
        let change = model
            .adjust(SettingsRowId::NotificationAnimation, SettingDirection::Next, &context)
            .expect("animation adjusts")
            .change;
        assert_eq!(change, ConfigChange::NotificationAnimation(false));
    }

    #[test]
    fn the_notifications_category_appears_exactly_once_between_behavior_and_keys() {
        let categories = SettingsModel::categories();
        assert_eq!(categories.iter().filter(|category| **category == SettingsCategory::Notifications).count(), 1);
        let behavior = categories.iter().position(|category| *category == SettingsCategory::Behavior);
        let notifications = categories.iter().position(|category| *category == SettingsCategory::Notifications);
        let keys = categories.iter().position(|category| *category == SettingsCategory::Keys);
        assert!(behavior < notifications && notifications < keys, "the category keeps its schema order");
        assert_eq!(SettingsCategory::Notifications.label(), "Notifications");
    }
}
