//! The pure Settings model used by the floating Settings panel.

use super::advanced::OverlayCorner;
use super::notification::NotificationSettings;
use super::schema::{SettingsCategory, visible_specs};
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
mod appearance;
mod context;
mod gate;
mod labels;
mod layout;
mod performance;
mod preferences;
mod row;
mod rows;
mod sidebar;
mod status;
mod terminal;

pub(crate) use labels::match_ranges;
pub(crate) use labels::{choice_adjustment, on_off, step_size};
pub(crate) use row::{SettingsAdjustment, SettingsRow, scrim_strength_change, size_adjustment};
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

/// Declare the live settings snapshot once: the input struct, its field docs,
/// the context, and the constructor that consumes the named inputs.
macro_rules! settings_context {
    ($(
        $(#[$field_doc:meta])*
        $field:ident: $ty:ty,
    )*) => {
        /// The named live values one Settings context is built from.
        ///
        /// Every field is named at the construction site, so two settings of
        /// the same type cannot be swapped silently.
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[allow(clippy::struct_excessive_bools, reason = "each bool is an independent live setting")]
        pub(crate) struct SettingsInputs {
            $(
                $(#[$field_doc])*
                pub(crate) $field: $ty,
            )*
        }

        #[cfg(test)]
        impl Default for SettingsInputs {
            fn default() -> Self {
                Self { $($field: Default::default(),)* }
            }
        }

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
            /// The shared animation item ceiling.
            /// The running modal-scrim settings.
            scrim: crate::config::ScrimSettings,
            /// Whether the tab strip is forced visible.
            tab_bar: bool,
            /// Whether two file panes are shown.
            dual_pane: bool,
            /// Whether the last session is restored on startup.
            restore_session: bool,
            /// Whether undo and redo survive a restart.
            persist_undo: bool,
        }

        impl SettingsContext {
            /// Create a Settings context from the shell's named live values.
            #[must_use]
            pub(crate) fn new(inputs: SettingsInputs) -> Self {
                let SettingsInputs { $($field),* } = inputs;
                Self {
                    $($field,)*
                    archive_index_cache: crate::config::ARCHIVE_INDEX_CACHE_DEFAULT,
                            scrim: crate::config::ScrimSettings::default(),
                    tab_bar: false,
                    dual_pane: false,
                    restore_session: false,
                    persist_undo: false,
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

            /// Carry the running persistent-undo setting into this snapshot.
            #[must_use]
            pub(crate) fn with_persist_undo(mut self, persist_undo: bool) -> Self {
                self.persist_undo = persist_undo;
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
    /// The global byte-size display units.
    size_units: crate::config::SizeUnits,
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
    /// The active tab's live browsing preferences.
    preferences: crate::browser::Preferences,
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
    /// How a multi-entry preview shows its entries.
    preview_entry_style: crate::config::preview::EntryStyle,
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
    /// Whether the region edges show their drag handles.
    resize_edges: bool,
    /// The status bar settings.
    status_bar: StatusBarSettings,
    /// Whether the debug overlay is visible.
    overlay_visible: bool,
    /// The debug overlay corner.
    overlay_corner: OverlayCorner,
    /// The live diagnostic level, including any session override.
    log_level: crate::log::Level,
    /// Whether the log console opens at startup.
    log_console: bool,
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
    /// The per-surface animation specs.
    animations: crate::config::AnimationSettings,
    /// The post-processing settings.
    fun: crate::config::FunSettings,
}

settings_getters! {
    SettingsContext {
        hidden_muted: bool,
        folder_icons: bool,
        resize_edges: bool,
        size_units: crate::config::SizeUnits,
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
        persist_undo: bool,
        sidebar: super::sidebar::SidebarSettings,
        double_click_ms: u16,
        drag_threshold_cells: u16,
        loading_delay_ms: u16,
        wheel_step: u16,
        preferences: crate::browser::Preferences,
        preview_width: u16,
        preview_enabled: bool,
        preview_wrap: WrapMode,
        preview_line_numbers: bool,
        preview_info: crate::config::preview::InfoMode,
        preview_info_details: bool,
        preview_divider: bool,
        preview_entry_style: crate::config::preview::EntryStyle,
        preview_folder_summary: bool,
        preview_tree_style: crate::config::preview::TreeStyle,
        preview_tree_connector_color: bool,
        preview_folder_icons: bool,
        preview_markdown_style: crate::config::preview::MarkdownStyle,
        type_to_search: bool,
        search_arrow_navigation: bool,
        recursive_search: bool,
        match_highlight: bool,
        overlay_visible: bool,
        overlay_corner: OverlayCorner,
        log_level: crate::log::Level,
        log_console: bool,
        icons: IconSettings,
        layout: BrowserLayout,
        fun: crate::config::FunSettings,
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
        labels::categories()
    }

    /// The visible rows that match a search query and category filter.
    ///
    /// The category filter applies to every query. A search caller passes
    /// `None` so a query reaches every category; an empty query with a category
    /// shows that category only.
    #[must_use]
    pub(crate) fn rows(
        &self,
        query: &str,
        context: &SettingsContext,
        category: Option<SettingsCategory>,
    ) -> Vec<SettingsRow> {
        let query = query.trim();
        let mut entries: Vec<labels::GatedRow> = visible_specs()
            .filter(|spec| category.is_none_or(|wanted| spec.category == wanted))
            .filter(|spec| gate::open(spec, context))
            .filter_map(|spec| {
                let row = self.row_for(spec, context)?;
                let parent = spec.gate.and_then(|gate| SettingsModel::row_id_for_key(gate.key));
                row_matches(&row, query).then_some(labels::GatedRow { row, parent })
            })
            .collect();
        if category.is_none_or(|wanted| wanted == SettingsCategory::Keys) {
            let table = context.keys().binding_table();
            for action in Action::all() {
                let shortcuts = table.get(action);
                let value = if shortcuts.is_empty() { "unbound".to_owned() } else { shortcuts.join(", ") };
                let row = SettingsRow {
                    id: SettingsRowId::Binding(action),
                    category: SettingsCategory::Keys,
                    label: action.label().to_owned(),
                    help: action.help(),
                    tradeoff: None,
                    value,
                    toggle: false,
                };
                if row_matches(&row, query) {
                    entries.push(labels::GatedRow { row, parent: None });
                }
            }
        }
        if category.is_none_or(|wanted| wanted == SettingsCategory::Advanced) {
            entries.extend(actions::rows(query).into_iter().map(|row| labels::GatedRow { row, parent: None }));
        }
        labels::order_rows(entries, &SettingsModel::categories())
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
            SettingsRowId::Animation(surface, field) => {
                Some(rows::animation_adjustment(self, surface, field, direction, context))
            }
            SettingsRowId::Terminal(key) => self.adjust_terminal(key, direction, context),
            SettingsRowId::Fun(key) => Some(rows::fun_adjustment(self, key, direction, context)),
            SettingsRowId::FileView
            | SettingsRowId::ShowHidden
            | SettingsRowId::Sort
            | SettingsRowId::SortDirection
            | SettingsRowId::Zoom => self.adjust_preferences(id, direction, context),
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
            SettingsRowId::SizeUnits => self.adjust_size_units(direction, context),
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
            | SettingsRowId::SidebarEnabled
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
            | SettingsRowId::ShowFreeSpace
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
            | SettingsRowId::PreviewEntryStyle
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
            | SettingsRowId::ResizeEdges
            | SettingsRowId::Wrap
            | SettingsRowId::TruncatePosition => self.adjust_layout(id, direction, context),
            SettingsRowId::StatusEnabled
            | SettingsRowId::StatusAlign
            | SettingsRowId::StatusPadding
            | SettingsRowId::StatusSurface
            | SettingsRowId::StatusCount
            | SettingsRowId::StatusShowSize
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
            SettingsRowId::LogLevel => choice_adjustment(
                self,
                &[
                    crate::log::Level::Off,
                    crate::log::Level::Error,
                    crate::log::Level::Warn,
                    crate::log::Level::Info,
                    crate::log::Level::Debug,
                ],
                context.log_level(),
                direction,
                ConfigChange::LogLevel,
            ),
            SettingsRowId::LogConsole => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::LogConsole(!context.log_console()),
            }),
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
            SettingsRowId::PersistentUndo => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PersistUndo(!context.persist_undo()),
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
                let choices = KeymapPreset::ALL;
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
    use super::{SettingDirection, SettingsContext, SettingsInputs, SettingsModel, SettingsRowId};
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

    /// The baseline named inputs for a Settings context in tests.
    fn inputs() -> SettingsInputs {
        SettingsInputs {
            ui_style: UiStyle::Solid,
            transparent_bg: TransparentBg::Off,
            size_units: crate::config::SizeUnits::Compact,
            thumbnail_fit: ThumbnailFit::Fit,
            icons: IconSettings::default(),
            layout: BrowserLayout::default(),
            sidebar: crate::config::SidebarSettings::default(),
            double_click_ms: crate::config::DOUBLE_CLICK_MS_DEFAULT,
            drag_threshold_cells: crate::config::DRAG_THRESHOLD_CELLS_DEFAULT,
            loading_delay_ms: crate::config::LOADING_DELAY_MS_DEFAULT,
            wheel_step: crate::config::WHEEL_STEP_DEFAULT,
            preferences: crate::browser::Preferences {
                show_hidden: false,
                sort: crate::browser::SortMode::Name,
                direction: crate::browser::SortDirection::Ascending,
                zoom: 0,
                view: crate::browser::ViewMode::Grid,
            },
            terminal: crate::config::TerminalSettings::default(),
            preview_width: crate::config::PREVIEW_WIDTH_DEFAULT,
            preview_enabled: false,
            preview_wrap: WrapMode::None,
            preview_line_numbers: true,
            preview_markdown_style: crate::config::preview::MarkdownStyle::Rendered,
            preview_info: crate::config::preview::InfoMode::Name,
            preview_info_details: false,
            preview_divider: true,
            preview_entry_style: crate::config::preview::EntryStyle::Tree,
            preview_folder_summary: false,
            preview_tree_style: crate::config::preview::TreeStyle::Line,
            preview_tree_connector_color: false,
            preview_folder_icons: true,
            type_to_search: true,
            search_arrow_navigation: true,
            recursive_search: false,
            match_highlight: true,
            hidden_muted: true,
            folder_icons: true,
            resize_edges: true,
            status_bar: crate::config::StatusBarSettings::default(),
            overlay_visible: false,
            overlay_corner: OverlayCorner::TopRight,
            log_level: crate::log::Level::Off,
            log_console: false,
            windowed_rendering: true,
            streamed_loading: true,
            smooth_scrolling: true,
            smooth_scroll_ms: 160,
            notifications: NotificationSettings::default(),
            thumbnails: true,
            thumbnail_file_cap: 25,
            thumbnail_cache: crate::thumbs::CacheMode::Disk,
            keys: KeyConfig::default(),
            context_menu: crate::config::ContextMenuSettings::default(),
            icon_cache: crate::thumbs::CacheMode::Disk,
            animations: crate::config::AnimationSettings::default(),
            fun: crate::config::FunSettings::default(),
        }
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
        SettingsContext::new(SettingsInputs {
            ui_style,
            transparent_bg,
            overlay_visible,
            overlay_corner,
            windowed_rendering,
            streamed_loading,
            smooth_scrolling,
            smooth_scroll_ms,
            thumbnails,
            ..inputs()
        })
    }

    #[test]
    fn named_inputs_keep_neighboring_settings_in_their_own_slots() {
        let context = SettingsContext::new(SettingsInputs {
            preview_enabled: true,
            preview_line_numbers: false,
            hidden_muted: false,
            folder_icons: true,
            ..inputs()
        });

        assert!(!context.hidden_muted(), "hidden files are not muted");
        assert!(context.folder_icons(), "folder artwork stays on");
        assert!(context.preview_enabled(), "the preview is open");
        assert!(!context.preview_line_numbers(), "the preview gutter is off");
    }

    #[test]
    fn only_the_implemented_rows_are_visible() {
        use crate::config::schema::SettingsCategory;

        let rows = model().rows("", &context(UiStyle::Solid), None);

        assert_eq!(rows.len(), 193);
        // Appearance leads, and the file-view preferences follow the theme rows.
        let leading: Vec<SettingsRowId> = rows.iter().take(14).map(|row| row.id).collect();
        assert_eq!(
            leading,
            vec![
                SettingsRowId::ThemeName,
                SettingsRowId::ThemeMode,
                SettingsRowId::UiStyle,
                SettingsRowId::TransparentBg,
                SettingsRowId::IconStyle,
                SettingsRowId::IconMode,
                SettingsRowId::ScrimStyle,
                SettingsRowId::ScrimStrength,
                SettingsRowId::SizeUnits,
                SettingsRowId::FileView,
                SettingsRowId::ShowHidden,
                SettingsRowId::Sort,
                SettingsRowId::SortDirection,
                SettingsRowId::Zoom,
            ]
        );

        // Rows follow one run per category in the panel's presentation order.
        let mut categories: Vec<SettingsCategory> = Vec::new();
        for row in &rows {
            if categories.last() != Some(&row.category) {
                assert!(!categories.contains(&row.category), "{:?} runs twice", row.category);
                categories.push(row.category);
            }
        }
        assert_eq!(categories, SettingsModel::categories());
        assert_eq!(categories.last(), Some(&SettingsCategory::Advanced), "Advanced closes the category column");

        // Each master toggle leads its category, above its gated children.
        for (category, master) in [
            (SettingsCategory::Sidebar, SettingsRowId::SidebarEnabled),
            (SettingsCategory::Preview, SettingsRowId::PreviewEnabled),
            (SettingsCategory::Terminal, SettingsRowId::Terminal(TerminalKey::Enabled)),
            (SettingsCategory::StatusBar, SettingsRowId::StatusEnabled),
        ] {
            let run: Vec<_> = rows.iter().filter(|row| row.category == category).collect();
            assert_eq!(run.first().map(|row| row.id), Some(master), "{category:?}");
        }

        assert!(rows.iter().all(|row| row.label != "bg"));
        let bindings = rows.iter().filter(|row| matches!(row.id, SettingsRowId::Binding(_))).count();
        assert_eq!(bindings, crate::keys::action::Action::all().count());
        assert_eq!(rows[rows.len() - 2].id, SettingsRowId::ClearCache);
        assert_eq!(rows[rows.len() - 1].id, SettingsRowId::ResetDefaults);

        let keys = model().rows("", &context(UiStyle::Solid), Some(SettingsCategory::Keys));
        assert_eq!(keys.len(), 75);
        assert_eq!(keys[0].id, SettingsRowId::KeymapPreset);
    }

    #[test]
    fn master_toggles_hide_their_dependent_rows() {
        use crate::config::schema::SettingsCategory;
        use crate::config::{
            AnimationSettings, ContextMenuSettings, SidebarSettings, StatusBarSettings, TerminalSettings,
        };

        let model = model();
        let sidebar_off = SettingsContext::new(SettingsInputs {
            sidebar: SidebarSettings::new(
                24,
                crate::config::SidebarTitle::Tfm,
                true,
                crate::config::TitlePosition::Left,
                crate::places::SectionVisibility::default(),
                true,
                false,
                true,
            ),
            ..inputs()
        });
        let rows = model.rows("", &sidebar_off, Some(SettingsCategory::Sidebar));
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), vec![SettingsRowId::SidebarEnabled]);

        let preview_off = context(UiStyle::Solid);
        let rows = model.rows("", &preview_off, Some(SettingsCategory::Preview));
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), vec![SettingsRowId::PreviewEnabled]);
        let preview_on = SettingsContext::new(SettingsInputs {
            preview_enabled: true,
            preview_info: crate::config::preview::InfoMode::Name,
            preview_entry_style: crate::config::preview::EntryStyle::List,
            ..inputs()
        });
        let rows = model.rows("", &preview_on, Some(SettingsCategory::Preview));
        let has = |id| rows.iter().any(|row| row.id == id);
        assert!(has(SettingsRowId::PreviewWidth));
        assert!(has(SettingsRowId::PreviewInfoDetails));
        assert!(!has(SettingsRowId::PreviewTreeStyle), "list entries hide the tree options");
        assert!(!has(SettingsRowId::PreviewFolderSummary), "list entries hide the tree summary");
        assert!(has(SettingsRowId::PreviewFolderIcons));

        let terminal_off = SettingsContext::new(SettingsInputs {
            terminal: TerminalSettings::new(12, 10, true, false, true, false, String::new(), true, false),
            ..inputs()
        });
        let rows = model.rows("", &terminal_off, Some(SettingsCategory::Terminal));
        assert_eq!(
            rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            vec![SettingsRowId::Terminal(TerminalKey::Enabled)]
        );

        let status_off = SettingsContext::new(SettingsInputs {
            status_bar: StatusBarSettings::default().apply(&ConfigChange::StatusBarEnabled(false)),
            ..inputs()
        });
        let rows = model.rows("", &status_off, Some(SettingsCategory::StatusBar));
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), vec![SettingsRowId::StatusEnabled]);

        let mut context_menu = ContextMenuSettings::default();
        context_menu.set_enabled(false);
        let context_off = SettingsContext::new(SettingsInputs { context_menu, ..inputs() });
        let rows = model.rows("", &context_off, Some(SettingsCategory::ContextMenu));
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), vec![SettingsRowId::ContextEnabled]);

        let rows = model.rows("", &context(UiStyle::Solid), Some(SettingsCategory::Animations));
        assert!(!rows.iter().any(|row| {
            matches!(
                row.id,
                SettingsRowId::Animation(crate::config::AnimationSurface::Files, crate::config::AnimationField::Fade)
            )
        }));
        let mut animations = AnimationSettings::default();
        animations.set(crate::config::AnimationSurface::Files, crate::config::AnimationValue::Enabled(true));
        let animation_on = SettingsContext::new(SettingsInputs { animations, ..inputs() });
        let rows = model.rows("", &animation_on, Some(SettingsCategory::Animations));
        let enabled = rows
            .iter()
            .position(|row| {
                row.id
                    == SettingsRowId::Animation(
                        crate::config::AnimationSurface::Files,
                        crate::config::AnimationField::Enabled,
                    )
            })
            .expect("the enabled row shows");
        let fade = rows
            .iter()
            .position(|row| {
                row.id
                    == SettingsRowId::Animation(
                        crate::config::AnimationSurface::Files,
                        crate::config::AnimationField::Fade,
                    )
            })
            .expect("the detail row shows");
        assert!(enabled < fade, "the enabled row leads its details");

        let no_hidden = context(UiStyle::Solid);
        let rows = model.rows("", &no_hidden, Some(SettingsCategory::FileView));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::HiddenMuted));
        let mut shown = context(UiStyle::Solid);
        shown.preferences.show_hidden = true;
        let rows = model.rows("", &shown, Some(SettingsCategory::FileView));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::HiddenMuted));
    }

    #[test]
    fn every_schema_spec_has_a_row_except_the_allowlist() {
        use crate::config::schema::{ConfigKey, specs};

        let context = context(UiStyle::Solid);
        for spec in specs() {
            let row = model().row_for(spec, &context);
            match spec.key {
                ConfigKey::ThemeOverride(_) | ConfigKey::Binding(_) => {
                    assert!(row.is_none(), "{:?} is intentionally rowless", spec.key);
                }
                ConfigKey::Animation(animation)
                    if animation.surface() == crate::config::AnimationSurface::DirectoryBar =>
                {
                    assert!(row.is_none(), "the directory-bar alias gets no second row");
                }
                ConfigKey::Animation(animation)
                    if animation.surface() == crate::config::AnimationSurface::Terminal
                        && animation.field() == crate::config::AnimationField::Enabled =>
                {
                    assert!(row.is_none(), "the terminal's always-off enabled field gets no row");
                }
                _ => assert!(row.is_some(), "{:?} has no Settings row", spec.key),
            }
        }
        let animation_specs = specs().filter(|spec| matches!(spec.key, ConfigKey::Animation(_))).count();
        assert_eq!(animation_specs, 88, "every surface field has a spec");
        let hidden = specs()
            .filter(|spec| {
                matches!(
                    spec.key,
                    ConfigKey::Animation(animation)
                        if animation.surface() == crate::config::AnimationSurface::DirectoryBar
                )
            })
            .count();
        assert_eq!(hidden, 8, "the directory bar's eight fields are hidden aliases");
    }

    #[test]
    fn an_animation_row_shows_its_surface_and_adjusts_one_field() {
        use crate::config::animation::{AnimationField, AnimationKey, AnimationSurface, AnimationValue};

        let model = model();
        let mut animations = crate::config::AnimationSettings::default();
        animations.set(AnimationSurface::Files, AnimationValue::Enabled(true));
        let context = SettingsContext::new(SettingsInputs { animations, ..inputs() });
        let id = SettingsRowId::Animation(AnimationSurface::Files, AnimationField::Fade);
        let rows = model.rows("", &context, Some(crate::config::schema::SettingsCategory::Animations));
        let row = rows.iter().find(|row| row.id == id).expect("the animation row shows");
        assert_eq!(row.label, "Files: Fade", "the label names its surface");
        assert_eq!(row.value, "100%");

        let adjustment = model.adjust(id, SettingDirection::Next, &context).expect("the row adjusts");
        assert_eq!(
            adjustment.change,
            ConfigChange::Animation(
                AnimationKey::new(AnimationSurface::Files, AnimationField::Fade),
                AnimationValue::Fade(0)
            ),
        );
    }

    #[test]
    fn a_top_bar_animation_row_edits_the_shared_top_bar_spec() {
        use crate::config::animation::{AnimationField, AnimationKey, AnimationSurface, AnimationValue};

        let model = model();
        let mut animations = crate::config::AnimationSettings::default();
        animations.set(AnimationSurface::TopBar, AnimationValue::Enabled(true));
        let context = SettingsContext::new(SettingsInputs { animations, ..inputs() });
        let id = SettingsRowId::Animation(AnimationSurface::TopBar, AnimationField::Fade);
        let rows = model.rows("", &context, Some(crate::config::schema::SettingsCategory::Animations));
        let row = rows.iter().find(|row| row.id == id).expect("the top-bar fade row shows");
        assert_eq!(row.label, "Top bar: Fade");

        let adjustment = model.adjust(id, SettingDirection::Next, &context).expect("the row adjusts");
        assert_eq!(
            adjustment.change,
            ConfigChange::Animation(
                AnimationKey::new(AnimationSurface::TopBar, AnimationField::Fade),
                AnimationValue::Fade(0)
            ),
        );
    }

    #[test]
    fn the_file_view_preference_rows_show_and_cycle() {
        use crate::browser::{BrowserPreferenceChange, Preferences, SortDirection, SortMode, ViewMode};

        let model = model();
        let context = context(UiStyle::Solid);
        let rows = model.rows("", &context, Some(super::SettingsCategory::FileView));
        let value = |id| rows.iter().find(|row| row.id == id).map(|row| row.value.clone()).expect("the row shows");
        assert_eq!(value(SettingsRowId::FileView), "Grid");
        assert_eq!(value(SettingsRowId::ShowHidden), "Off");
        assert_eq!(value(SettingsRowId::Sort), "Name");
        assert_eq!(value(SettingsRowId::SortDirection), "Ascending");
        assert_eq!(value(SettingsRowId::Zoom), "0");

        let changed = |id, direction| model.adjust(id, direction, &context).expect("the row adjusts").change;
        assert_eq!(
            changed(SettingsRowId::FileView, SettingDirection::Next),
            ConfigChange::BrowserPreference(BrowserPreferenceChange::View(ViewMode::List))
        );
        assert_eq!(
            changed(SettingsRowId::ShowHidden, SettingDirection::Next),
            ConfigChange::BrowserPreference(BrowserPreferenceChange::ShowHidden(true))
        );
        assert_eq!(
            changed(SettingsRowId::Sort, SettingDirection::Next),
            ConfigChange::BrowserPreference(BrowserPreferenceChange::Sort(SortMode::Size))
        );
        assert_eq!(
            changed(SettingsRowId::Sort, SettingDirection::Previous),
            ConfigChange::BrowserPreference(BrowserPreferenceChange::Sort(SortMode::Type))
        );
        assert_eq!(
            changed(SettingsRowId::SortDirection, SettingDirection::Next),
            ConfigChange::BrowserPreference(BrowserPreferenceChange::SortDirection(SortDirection::Descending))
        );
        assert_eq!(
            changed(SettingsRowId::Zoom, SettingDirection::Next),
            ConfigChange::BrowserPreference(BrowserPreferenceChange::Zoom(1))
        );

        let live = SettingsContext::new(SettingsInputs {
            preferences: Preferences {
                show_hidden: true,
                sort: SortMode::Modified,
                direction: SortDirection::Descending,
                zoom: 3,
                view: ViewMode::List,
            },
            ..inputs()
        });
        let rows = model.rows("", &live, Some(super::SettingsCategory::FileView));
        let value = |id| rows.iter().find(|row| row.id == id).map(|row| row.value.clone()).expect("the row shows");
        assert_eq!(value(SettingsRowId::FileView), "List");
        assert_eq!(value(SettingsRowId::ShowHidden), "On");
        assert_eq!(value(SettingsRowId::Sort), "Modified");
        assert_eq!(value(SettingsRowId::SortDirection), "Descending");
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::Zoom), "list view hides the grid zoom row");

        let grid = SettingsContext::new(SettingsInputs {
            preferences: Preferences {
                show_hidden: false,
                sort: SortMode::Name,
                direction: SortDirection::Ascending,
                zoom: 3,
                view: ViewMode::Grid,
            },
            ..inputs()
        });
        let rows = model.rows("", &grid, Some(super::SettingsCategory::FileView));
        let zoom = rows.iter().find(|row| row.id == SettingsRowId::Zoom).expect("the grid zoom shows");
        assert_eq!(zoom.value, "3");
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

        let adjustment =
            model.adjust(SettingsRowId::LogConsole, SettingDirection::Next, &off).expect("the console should flip on");
        assert_eq!(adjustment.change, ConfigChange::LogConsole(true));
        let console_on = SettingsContext { log_console: true, ..context(UiStyle::Solid) };
        let adjustment = model
            .adjust(SettingsRowId::LogConsole, SettingDirection::Next, &console_on)
            .expect("the console should flip off");
        assert_eq!(adjustment.change, ConfigChange::LogConsole(false));
    }

    #[test]
    fn the_console_row_appears_only_when_logging_is_on() {
        let model = model();
        let off = context(UiStyle::Solid);
        let rows = model.rows("", &off, Some(super::SettingsCategory::Advanced));
        assert!(rows.iter().all(|row| row.id != SettingsRowId::LogConsole), "off hides the console row");

        let warn = SettingsContext { log_level: crate::log::Level::Warn, ..context(UiStyle::Solid) };
        let rows = model.rows("", &warn, Some(super::SettingsCategory::Advanced));
        let console = rows.iter().find(|row| row.id == SettingsRowId::LogConsole).expect("the console row shows");
        assert_eq!(console.value, "Off");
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
        let value = |id| rows.iter().find(|row| row.id == id).map(|row| row.value.clone()).expect("the row shows");
        assert_eq!(value(SettingsRowId::WindowedRendering), "Off");
        assert_eq!(value(SettingsRowId::StreamedLoading), "Off");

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
        let value = |id| rows.iter().find(|row| row.id == id).map(|row| row.value.clone()).expect("the row shows");
        assert_eq!(value(SettingsRowId::Thumbnails), "Off");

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

        let mut preferences = inputs().preferences;
        preferences.view = crate::browser::ViewMode::List;
        let list = SettingsContext::new(SettingsInputs { preferences, ..inputs() });
        let rows = model().rows("", &list, Some(super::SettingsCategory::FileView));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::TileWidth));
        assert!(rows.iter().any(|row| row.id == SettingsRowId::ListRowHeight));
    }

    #[test]
    fn the_ellipsis_row_is_gated_by_the_wrap_mode() {
        let wrapped = SettingsContext::new(SettingsInputs {
            layout: BrowserLayout::default().apply(LayoutChange::Wrap(WrapMode::Word)),
            ..inputs()
        });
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

        let max = SettingsContext::new(SettingsInputs {
            layout: BrowserLayout::default().apply(LayoutChange::TileWidth(TILE_WIDTH_RANGE.1)),
            ..inputs()
        });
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
        assert!(rows.iter().any(|row| row.id == SettingsRowId::StatusTransientMs));

        let off = SettingsContext::new(SettingsInputs {
            status_bar: crate::config::StatusBarSettings::default()
                .apply(&ConfigChange::StatusBarCount(crate::config::CountStyle::None))
                .apply(&ConfigChange::StatusBarShowSize(false))
                .apply(&ConfigChange::StatusBarTransient(false)),
            ..inputs()
        });
        let rows = model.rows("", &off, Some(super::SettingsCategory::StatusBar));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::StatusShowBreakdown));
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

        let on = SettingsContext::new(SettingsInputs {
            sidebar: crate::config::SidebarSettings::new(
                24,
                crate::config::SidebarTitle::Tfm,
                true,
                crate::config::TitlePosition::Left,
                crate::places::SectionVisibility::default(),
                true,
                true,
                true,
            ),
            ..inputs()
        });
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
    fn the_keymap_preset_row_cycles_every_preset() {
        use crate::keys::presets::KeymapPreset;

        let model = model();
        let mut current = KeymapPreset::default();
        let mut seen = vec![current];
        for _ in 1..KeymapPreset::ALL.len() {
            let context =
                SettingsContext::new(SettingsInputs { keys: KeyConfig::new(current, Vec::new()), ..inputs() });
            let adjustment = model
                .adjust(SettingsRowId::KeymapPreset, SettingDirection::Next, &context)
                .expect("the preset should cycle");
            let ConfigChange::KeymapPreset(next) = adjustment.change else {
                panic!("the preset row should emit a preset change");
            };
            current = next;
            seen.push(current);
        }
        assert_eq!(seen, KeymapPreset::ALL);
        let context = SettingsContext::new(SettingsInputs { keys: KeyConfig::new(current, Vec::new()), ..inputs() });
        let adjustment = model
            .adjust(SettingsRowId::KeymapPreset, SettingDirection::Next, &context)
            .expect("the preset should wrap");
        assert_eq!(adjustment.change, ConfigChange::KeymapPreset(KeymapPreset::Tfm));
        let rows = model.rows("", &context, Some(super::SettingsCategory::Keys));
        assert_eq!(rows[0].value, current.label());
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
            .adjust(SettingsRowId::ShowFreeSpace, SettingDirection::Next, &context)
            .expect("the free-space flag should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarShowFreeSpace(true));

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

        let adjustment = model
            .adjust(SettingsRowId::SidebarEnabled, SettingDirection::Next, &context)
            .expect("the sidebar master toggle should adjust");
        assert_eq!(adjustment.change, ConfigChange::SidebarEnabled(false));

        let rows = model.rows("", &context, Some(super::SettingsCategory::Sidebar));
        let enabled = rows.iter().find(|row| row.id == SettingsRowId::SidebarEnabled).expect("the row exists");
        assert_eq!(enabled.value, "On");
        let titles = rows.iter().find(|row| row.id == SettingsRowId::SectionTitles).expect("the row exists");
        assert_eq!(titles.value, "Off");
        let devices = rows.iter().find(|row| row.id == SettingsRowId::ShowDevices).expect("the row exists");
        assert_eq!(devices.value, "On");
        let free_space = rows.iter().find(|row| row.id == SettingsRowId::ShowFreeSpace).expect("the row exists");
        assert_eq!(free_space.value, "Off");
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
        assert_eq!(rows.len(), 8, "the shell row is TOML-only");

        let enabled = model
            .adjust(SettingsRowId::Terminal(TerminalKey::Enabled), SettingDirection::Next, &context)
            .expect("the enabled row adjusts");
        assert_eq!(enabled.change, ConfigChange::TerminalEnabled(false));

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
        // The terminal settings plus the seven surface-prefixed terminal animation rows.
        assert_eq!(model.rows("terminal", &context(UiStyle::Solid), None).len(), 15);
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
        assert_eq!(super::match_ranges("Café", "café"), vec![0..5], "non-ASCII letters compare exactly");
        assert_eq!(super::match_ranges("É", "é"), Vec::<std::ops::Range<usize>>::new(), "only ASCII folds");
    }

    #[test]
    fn the_search_rows_toggle_their_flags() {
        let model = model();
        let mut context = context(UiStyle::Solid);
        context.preferences.show_hidden = true;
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
    fn size_units_cycles_in_the_documented_order() {
        use crate::config::SizeUnits;

        let model = model();
        let rows = model.rows("", &context(UiStyle::Solid), Some(super::SettingsCategory::Appearance));
        let row = rows.iter().find(|row| row.id == SettingsRowId::SizeUnits).expect("the size row exists");
        assert_eq!(row.label, "Size units");
        assert_eq!(row.value, "Compact");
        let changed = |current, direction| {
            let live = SettingsContext::new(SettingsInputs { size_units: current, ..inputs() });
            model.adjust(SettingsRowId::SizeUnits, direction, &live).expect("the size row adjusts").change
        };
        assert_eq!(changed(SizeUnits::Compact, SettingDirection::Next), ConfigChange::SizeUnits(SizeUnits::Binary));
        assert_eq!(changed(SizeUnits::Binary, SettingDirection::Next), ConfigChange::SizeUnits(SizeUnits::Decimal));
        assert_eq!(changed(SizeUnits::Decimal, SettingDirection::Next), ConfigChange::SizeUnits(SizeUnits::Bytes));
        assert_eq!(changed(SizeUnits::Bytes, SettingDirection::Next), ConfigChange::SizeUnits(SizeUnits::Compact));
        assert_eq!(changed(SizeUnits::Compact, SettingDirection::Previous), ConfigChange::SizeUnits(SizeUnits::Bytes));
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

        let forced = SettingsContext::new(SettingsInputs {
            icons: IconSettings::default().with_style(IconStyle::Filled).with_mode(IconMode::Glyph),
            ..inputs()
        });
        let adjustment = model
            .adjust(SettingsRowId::IconMode, SettingDirection::Next, &forced)
            .expect("the icon mode should adjust");
        assert_eq!(adjustment.change, ConfigChange::IconMode(IconMode::Raster));
    }

    #[test]
    fn preview_tree_rows_toggle_and_cycle() {
        let model = model();
        let base = SettingsContext::new(SettingsInputs { preview_enabled: true, ..inputs() });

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
    #[test]
    fn the_fun_category_gates_its_rows_on_a_selected_effect() {
        use crate::config::schema::{FunKey, SettingsCategory};
        use crate::config::{FunSettings, IconEffect, IconEffectDirection, IconEffectSettings, PostEffect};

        let none = context(UiStyle::Solid);
        let rows = model().rows("", &none, Some(SettingsCategory::Fun));
        assert_eq!(rows.len(), 2, "none shows the post effect and icon effect rows only");
        assert_eq!(rows[0].id, SettingsRowId::Fun(FunKey::PostProcessing));
        assert_eq!(rows[1].id, SettingsRowId::Fun(FunKey::IconEffect));

        let selected = SettingsContext::new(SettingsInputs {
            fun: FunSettings::new(PostEffect::Scanlines, false, 50),
            ..inputs()
        });
        let rows = model().rows("", &selected, Some(SettingsCategory::Fun));
        assert_eq!(rows.len(), 4, "a post effect opens the mode and intensity rows plus the icon effect row");
        let value = |rows: &[super::SettingsRow], id| {
            rows.iter().find(|row| row.id == id).map(|row| row.value.clone()).expect("the row shows")
        };
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::PostProcessing)), "Scanlines");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::AnimatedEffect)), "Off");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::Intensity)), "50%");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffect)), "None");

        let shadow = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::new(IconEffect::Shadow, 70, IconEffectDirection::UpLeft, 45, 9, true),
            ),
            ..inputs()
        });
        let rows = model().rows("", &shadow, Some(SettingsCategory::Fun));
        assert_eq!(rows.len(), 6, "a shadow opens intensity, direction, spread, and rainbow");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffect)), "Shadow");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffectIntensity)), "70%");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffectDirection)), "up-left");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffectSpread)), "45%");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffectRainbow)), "On");
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::Fun(FunKey::IconEffectBlock)));

        let glow = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::default().with_effect(IconEffect::Glow),
            ),
            ..inputs()
        });
        let rows = model().rows("", &glow, Some(SettingsCategory::Fun));
        assert_eq!(rows.len(), 5, "glow opens intensity, spread, and rainbow, not direction or block");
        assert!(rows.iter().any(|row| row.id == SettingsRowId::Fun(FunKey::IconEffectSpread)));
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::Fun(FunKey::IconEffectDirection)));

        let pixelate = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::default().with_effect(IconEffect::Pixelate).with_block(9),
            ),
            ..inputs()
        });
        let rows = model().rows("", &pixelate, Some(SettingsCategory::Fun));
        assert_eq!(rows.len(), 5, "pixelate opens intensity, block, and rainbow, not direction or spread");
        assert_eq!(value(&rows, SettingsRowId::Fun(FunKey::IconEffectBlock)), "9 px");
        assert!(!rows.iter().any(|row| row.id == SettingsRowId::Fun(FunKey::IconEffectSpread)));

        let found = model().rows("up-left", &shadow, None);
        assert!(
            found.iter().any(|row| row.id == SettingsRowId::Fun(FunKey::IconEffectDirection)),
            "the direction spelling is searchable"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one test covers every Fun row control")]
    fn the_fun_rows_cycle_toggle_and_step() {
        use crate::config::schema::FunKey;
        use crate::config::{FunChange, FunSettings, IconEffect, IconEffectDirection, IconEffectSettings, PostEffect};

        let context = SettingsContext::new(SettingsInputs {
            fun: FunSettings::new(PostEffect::Scanlines, false, 50),
            ..inputs()
        });
        let model = model();
        let changed =
            |key, direction| model.adjust(SettingsRowId::Fun(key), direction, &context).expect("adjusts").change;

        assert_eq!(
            changed(FunKey::PostProcessing, SettingDirection::Next),
            ConfigChange::Fun(FunChange::PostProcessing(PostEffect::Noise))
        );
        assert_eq!(
            changed(FunKey::PostProcessing, SettingDirection::Previous),
            ConfigChange::Fun(FunChange::PostProcessing(PostEffect::Saturation))
        );
        assert_eq!(
            changed(FunKey::AnimatedEffect, SettingDirection::Next),
            ConfigChange::Fun(FunChange::AnimatedEffect(true))
        );
        assert_eq!(changed(FunKey::Intensity, SettingDirection::Next), ConfigChange::Fun(FunChange::Intensity(60)));
        assert_eq!(changed(FunKey::Intensity, SettingDirection::Previous), ConfigChange::Fun(FunChange::Intensity(40)));

        let first =
            SettingsContext::new(SettingsInputs { fun: FunSettings::new(PostEffect::None, false, 0), ..inputs() });
        let last = SettingsContext::new(SettingsInputs {
            fun: FunSettings::new(PostEffect::RainbowText, false, 100),
            ..inputs()
        });
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::PostProcessing), SettingDirection::Previous, &first)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::PostProcessing(PostEffect::RainbowText)),
            "the effect list wraps backward"
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::PostProcessing), SettingDirection::Next, &last)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::PostProcessing(PostEffect::None)),
            "the effect list wraps forward"
        );
        assert_eq!(
            model.adjust(SettingsRowId::Fun(FunKey::Intensity), SettingDirection::Next, &last).expect("adjusts").change,
            ConfigChange::Fun(FunChange::Intensity(0)),
            "the intensity uses the shared bounded step"
        );

        let icon = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::new(IconEffect::Shadow, 50, IconEffectDirection::DownRight, 30, 2, false),
            ),
            ..inputs()
        });
        let icon_changed =
            |key, direction| model.adjust(SettingsRowId::Fun(key), direction, &icon).expect("adjusts").change;
        assert_eq!(
            icon_changed(FunKey::IconEffect, SettingDirection::Next),
            ConfigChange::Fun(FunChange::IconEffect(IconEffect::Glow))
        );
        assert_eq!(
            icon_changed(FunKey::IconEffect, SettingDirection::Previous),
            ConfigChange::Fun(FunChange::IconEffect(IconEffect::None))
        );
        let icon_first = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::default().with_effect(IconEffect::None),
            ),
            ..inputs()
        });
        let icon_last = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::default()
                    .with_effect(IconEffect::Chromatic)
                    .with_intensity(100)
                    .with_direction(IconEffectDirection::UpLeft)
                    .with_spread(100)
                    .with_block(16)
                    .with_rainbow(true),
            ),
            ..inputs()
        });
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffect), SettingDirection::Previous, &icon_first)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffect(IconEffect::Chromatic)),
            "the icon effect list wraps backward"
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffect), SettingDirection::Next, &icon_last)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffect(IconEffect::None)),
            "the icon effect list wraps forward"
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectIntensity, SettingDirection::Next),
            ConfigChange::Fun(FunChange::IconEffectIntensity(60))
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectIntensity, SettingDirection::Previous),
            ConfigChange::Fun(FunChange::IconEffectIntensity(40))
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffectIntensity), SettingDirection::Next, &icon_last)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffectIntensity(0)),
            "the icon intensity wraps at the top"
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectDirection, SettingDirection::Next),
            ConfigChange::Fun(FunChange::IconEffectDirection(IconEffectDirection::Down))
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectDirection, SettingDirection::Previous),
            ConfigChange::Fun(FunChange::IconEffectDirection(IconEffectDirection::Right))
        );
        let up = SettingsContext::new(SettingsInputs {
            fun: FunSettings::with_icon_effect(
                PostEffect::None,
                false,
                50,
                IconEffectSettings::default().with_effect(IconEffect::Shadow).with_direction(IconEffectDirection::Up),
            ),
            ..inputs()
        });
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffectDirection), SettingDirection::Previous, &up)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffectDirection(IconEffectDirection::UpLeft)),
            "the direction list wraps backward"
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffectDirection), SettingDirection::Next, &icon_last)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffectDirection(IconEffectDirection::Up)),
            "the direction list wraps forward"
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectSpread, SettingDirection::Next),
            ConfigChange::Fun(FunChange::IconEffectSpread(35))
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectSpread, SettingDirection::Previous),
            ConfigChange::Fun(FunChange::IconEffectSpread(25))
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffectSpread), SettingDirection::Next, &icon_last)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffectSpread(0)),
            "the spread wraps at the top"
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectBlock, SettingDirection::Next),
            ConfigChange::Fun(FunChange::IconEffectBlock(3))
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectBlock, SettingDirection::Previous),
            ConfigChange::Fun(FunChange::IconEffectBlock(1))
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffectBlock), SettingDirection::Previous, &icon)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffectBlock(1)),
            "the block clamps at one"
        );
        assert_eq!(
            model
                .adjust(SettingsRowId::Fun(FunKey::IconEffectBlock), SettingDirection::Next, &icon_last)
                .expect("adjusts")
                .change,
            ConfigChange::Fun(FunChange::IconEffectBlock(1)),
            "the block wraps at sixteen"
        );
        assert_eq!(
            icon_changed(FunKey::IconEffectRainbow, SettingDirection::Next),
            ConfigChange::Fun(FunChange::IconEffectRainbow(true))
        );

        let mut settings = FunSettings::with_icon_effect(
            PostEffect::None,
            false,
            50,
            IconEffectSettings::default()
                .with_effect(IconEffect::Chromatic)
                .with_intensity(100)
                .with_direction(IconEffectDirection::UpLeft)
                .with_spread(100)
                .with_block(16)
                .with_rainbow(true),
        );
        settings.apply(FunChange::IconEffect(IconEffect::Gradient));
        assert_eq!(settings.icon_effect().intensity(), 100, "hidden intensity stays stored");
        assert_eq!(settings.icon_effect().direction(), IconEffectDirection::UpLeft, "hidden direction stays stored");
        assert_eq!(settings.icon_effect().spread(), 100, "hidden spread stays stored");
        assert_eq!(settings.icon_effect().block(), 16, "hidden block stays stored");
        assert!(settings.icon_effect().rainbow(), "rainbow stays stored");
        assert_eq!(settings.icon_effect().effect(), IconEffect::Gradient);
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
