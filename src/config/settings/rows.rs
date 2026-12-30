//! The schema-key to row-id map and every row's current value text.

use super::{
    SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRow,
    labels::{mode_label, next_index, step_size, theme_label},
    on_off, performance,
};
use crate::config::animation::{AnimationField, AnimationSpec, AnimationSurface, AnimationValue, Ease, SlideDir};
use crate::config::schema::{
    AdvancedKey, BehaviorKey, ConfigKey, ContextMenuKey, FileViewKey, FunKey, NotificationKey, PreviewKey, SettingSpec,
    SidebarKey, StatusBarKey, TerminalKey,
};
use crate::config::{
    FUN_INTENSITY_DEFAULT, FUN_INTENSITY_RANGE, FunChange, ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_BLOCK_RANGE,
    ICON_EFFECT_INTENSITY_DEFAULT, ICON_EFFECT_INTENSITY_RANGE, ICON_EFFECT_SPREAD_DEFAULT, ICON_EFFECT_SPREAD_RANGE,
    IconEffect, IconEffectDirection, PostEffect,
};
use crate::keys::action::Action;

impl SettingsModel {
    /// The stable row id for one schema key.
    #[allow(clippy::too_many_lines, reason = "one exhaustive row map keeps every key in one place")]
    pub(super) fn row_id_for_key(key: ConfigKey) -> Option<SettingsRowId> {
        Some(match key {
            ConfigKey::ThemeName => SettingsRowId::ThemeName,
            ConfigKey::ThemeMode => SettingsRowId::ThemeMode,
            ConfigKey::UiStyle => SettingsRowId::UiStyle,
            ConfigKey::TransparentBg => SettingsRowId::TransparentBg,
            ConfigKey::SizeUnits => SettingsRowId::SizeUnits,
            ConfigKey::ScrimStyle => SettingsRowId::ScrimStyle,
            ConfigKey::ScrimStrength => SettingsRowId::ScrimStrength,
            ConfigKey::IconStyle => SettingsRowId::IconStyle,
            ConfigKey::ThemeOverride(_) | ConfigKey::Binding(_) => return None,
            ConfigKey::IconMode => SettingsRowId::IconMode,
            ConfigKey::Sidebar(sidebar_key) => match sidebar_key {
                SidebarKey::Enabled => SettingsRowId::SidebarEnabled,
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
                SidebarKey::ShowFreeSpace => SettingsRowId::ShowFreeSpace,
            },
            ConfigKey::Notification(notification_key) => match notification_key {
                NotificationKey::DurationMs => SettingsRowId::NotificationDurationMs,
                NotificationKey::Verbosity => SettingsRowId::NotificationVerbosity,
                NotificationKey::Desktop => SettingsRowId::NotificationDesktop,
                NotificationKey::Position => SettingsRowId::NotificationPosition,
                NotificationKey::BarStyle => SettingsRowId::NotificationBarStyle,
                NotificationKey::ShowIcons => SettingsRowId::NotificationShowIcons,
                NotificationKey::Animation => SettingsRowId::NotificationAnimation,
            },
            ConfigKey::KeymapPreset => SettingsRowId::KeymapPreset,
            ConfigKey::FileView(browser_key) => match browser_key {
                FileViewKey::TileWidth => SettingsRowId::TileWidth,
                FileViewKey::TileHeight => SettingsRowId::TileHeight,
                FileViewKey::Gap => SettingsRowId::Gap,
                FileViewKey::IconSize => SettingsRowId::IconSize,
                FileViewKey::ListRowHeight => SettingsRowId::ListRowHeight,
                FileViewKey::ThumbnailFit => SettingsRowId::ThumbnailFit,
                FileViewKey::Wrap => SettingsRowId::Wrap,
                FileViewKey::TruncatePosition => SettingsRowId::TruncatePosition,
                FileViewKey::TypeToSearch => SettingsRowId::TypeToSearch,
                FileViewKey::SearchArrowNavigation => SettingsRowId::SearchArrowNavigation,
                FileViewKey::RecursiveSearch => SettingsRowId::RecursiveSearch,
                FileViewKey::MatchHighlight => SettingsRowId::MatchHighlight,
                FileViewKey::HiddenMuted => SettingsRowId::HiddenMuted,
                FileViewKey::FolderIcons => SettingsRowId::FolderIcons,
                FileViewKey::TabBar => SettingsRowId::TabBar,
                FileViewKey::DualPane => SettingsRowId::DualPane,
                FileViewKey::View => SettingsRowId::FileView,
                FileViewKey::ShowHidden => SettingsRowId::ShowHidden,
                FileViewKey::Sort => SettingsRowId::Sort,
                FileViewKey::SortDirection => SettingsRowId::SortDirection,
                FileViewKey::Zoom => SettingsRowId::Zoom,
            },
            ConfigKey::Behavior(behavior_key) => match behavior_key {
                BehaviorKey::DoubleClickMs => SettingsRowId::DoubleClickMs,
                BehaviorKey::DragThresholdCells => SettingsRowId::DragThresholdCells,
                BehaviorKey::LoadingDelayMs => SettingsRowId::LoadingDelayMs,
                BehaviorKey::WheelStep => SettingsRowId::WheelStep,
                BehaviorKey::SmoothScrolling => SettingsRowId::SmoothScrolling,
                BehaviorKey::SmoothScrollMs => SettingsRowId::SmoothScrollMs,
                BehaviorKey::RestoreSession => SettingsRowId::RestoreSession,
                BehaviorKey::ResizeEdges => SettingsRowId::ResizeEdges,
                BehaviorKey::PersistUndo => SettingsRowId::PersistentUndo,
            },
            ConfigKey::Terminal(terminal_key) => SettingsRowId::Terminal(terminal_key),
            ConfigKey::Preview(preview_key) => match preview_key {
                PreviewKey::Width => SettingsRowId::PreviewWidth,
                PreviewKey::Enabled => SettingsRowId::PreviewEnabled,
                PreviewKey::Wrap => SettingsRowId::PreviewWrap,
                PreviewKey::LineNumbers => SettingsRowId::PreviewLineNumbers,
                PreviewKey::MarkdownStyle => SettingsRowId::PreviewMarkdownStyle,
                PreviewKey::Info => SettingsRowId::PreviewInfo,
                PreviewKey::InfoDetails => SettingsRowId::PreviewInfoDetails,
                PreviewKey::Divider => SettingsRowId::PreviewDivider,
                PreviewKey::EntryStyle => SettingsRowId::PreviewEntryStyle,
                PreviewKey::FolderSummary => SettingsRowId::PreviewFolderSummary,
                PreviewKey::TreeStyle => SettingsRowId::PreviewTreeStyle,
                PreviewKey::TreeConnectorColor => SettingsRowId::PreviewTreeConnectorColor,
                PreviewKey::FolderIcons => SettingsRowId::PreviewFolderIcons,
            },
            ConfigKey::StatusBar(status_key) => match status_key {
                StatusBarKey::Enabled => SettingsRowId::StatusEnabled,
                StatusBarKey::Align => SettingsRowId::StatusAlign,
                StatusBarKey::Padding => SettingsRowId::StatusPadding,
                StatusBarKey::Surface => SettingsRowId::StatusSurface,
                StatusBarKey::Count => SettingsRowId::StatusCount,
                StatusBarKey::ShowSize => SettingsRowId::StatusShowSize,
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
                AdvancedKey::LogLevel => SettingsRowId::LogLevel,
                AdvancedKey::LogConsole => SettingsRowId::LogConsole,
            },
            ConfigKey::Performance(performance_key) => performance::row_id(performance_key),
            ConfigKey::Animation(animation) => SettingsRowId::Animation(animation.surface(), animation.field()),
            ConfigKey::ContextMenu(context_key) => match context_key {
                ContextMenuKey::Enabled => SettingsRowId::ContextEnabled,
                ContextMenuKey::ShowIcons => SettingsRowId::ContextShowIcons,
                ContextMenuKey::ShowShortcuts => SettingsRowId::ContextShowShortcuts,
                ContextMenuKey::LabelCounts => SettingsRowId::ContextLabelCounts,
                ContextMenuKey::ShowHeader => SettingsRowId::ContextShowHeader,
                ContextMenuKey::ShowCustomizeRow => SettingsRowId::ContextShowCustomizeRow,
                ContextMenuKey::TypeAhead => SettingsRowId::ContextTypeAhead,
                ContextMenuKey::AnimateReorder => SettingsRowId::ContextAnimateReorder,
                ContextMenuKey::ReorderMs => SettingsRowId::ContextReorderMs,
            },
            ConfigKey::Fun(fun_key) => SettingsRowId::Fun(fun_key),
        })
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive row map keeps every key in one place")]
    pub(super) fn row_for(&self, spec: SettingSpec, context: &SettingsContext) -> Option<SettingsRow> {
        let id = Self::row_id_for_key(spec.key)?;
        if matches!(
            spec.key,
            ConfigKey::Animation(animation)
                if animation.surface() == AnimationSurface::DirectoryBar
                    || (animation.surface() == AnimationSurface::Terminal
                        && animation.field() == AnimationField::Enabled)
        ) {
            return None;
        }
        let value = self.row_value(id, context);
        // No divider or header row kind exists in the Settings view, so an
        // animation row names its surface in the label instead (TD-182).
        let label = match id {
            SettingsRowId::Animation(surface, field) => format!("{}: {}", surface.label(), field.label()),
            _ => spec.label.to_owned(),
        };
        Some(SettingsRow {
            id,
            category: spec.category,
            label,
            help: spec.help,
            tradeoff: spec.tradeoff,
            value,
            toggle: spec.kind == crate::config::schema::SettingKind::Boolean,
        })
    }

    /// The current human-readable value for one row.
    #[allow(clippy::too_many_lines, reason = "one exhaustive value map keeps every row in one place")]
    pub(super) fn row_value(&self, id: SettingsRowId, context: &SettingsContext) -> String {
        match id {
            SettingsRowId::ThemeName => theme_label(self.settings.name()),
            SettingsRowId::ThemeMode => mode_label(self.settings.mode()),
            SettingsRowId::UiStyle => context.ui_style.label().to_owned(),
            SettingsRowId::TransparentBg => context.transparent_bg.label().to_owned(),
            SettingsRowId::SizeUnits => context.size_units().label().to_owned(),
            SettingsRowId::ScrimStyle => context.scrim().style().label().to_owned(),
            SettingsRowId::ScrimStrength => format!("{}%", context.scrim().strength()),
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
            SettingsRowId::SidebarEnabled => on_off(context.sidebar().enabled()),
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
            SettingsRowId::ShowFreeSpace => on_off(context.sidebar().show_free_space()),
            SettingsRowId::DoubleClickMs => format!("{} ms", context.double_click_ms()),
            SettingsRowId::DragThresholdCells => format!("{} cells", context.drag_threshold_cells()),
            SettingsRowId::LoadingDelayMs => format!("{} ms", context.loading_delay_ms()),
            SettingsRowId::WheelStep => match context.view() {
                crate::config::BrowserView::Grid => format!("{} cells", context.wheel_step()),
                crate::config::BrowserView::List => format!("{} rows", context.wheel_step()),
            },
            SettingsRowId::Terminal(key) => match key {
                TerminalKey::Enabled => on_off(context.terminal().enabled()),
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
            SettingsRowId::PreviewMarkdownStyle => context.preview_markdown_style().label().to_owned(),
            SettingsRowId::PreviewInfo => context.preview_info().label().to_owned(),
            SettingsRowId::PreviewInfoDetails => on_off(context.preview_info_details()),
            SettingsRowId::PreviewDivider => on_off(context.preview_divider()),
            SettingsRowId::PreviewEntryStyle => context.preview_entry_style().label().to_owned(),
            SettingsRowId::PreviewFolderSummary => on_off(context.preview_folder_summary()),
            SettingsRowId::PreviewTreeStyle => context.preview_tree_style().label().to_owned(),
            SettingsRowId::PreviewTreeConnectorColor => on_off(context.preview_tree_connector_color()),
            SettingsRowId::PreviewFolderIcons => on_off(context.preview_folder_icons()),
            SettingsRowId::TypeToSearch => on_off(context.type_to_search()),
            SettingsRowId::SearchArrowNavigation => on_off(context.search_arrow_navigation()),
            SettingsRowId::RecursiveSearch => on_off(context.recursive_search()),
            SettingsRowId::MatchHighlight => on_off(context.match_highlight()),
            SettingsRowId::HiddenMuted => on_off(context.hidden_muted()),
            SettingsRowId::FolderIcons => on_off(context.folder_icons()),
            SettingsRowId::TabBar => on_off(context.tab_bar()),
            SettingsRowId::DualPane => on_off(context.dual_pane()),
            SettingsRowId::FileView => match context.view() {
                crate::browser::ViewMode::Grid => "Grid".to_owned(),
                crate::browser::ViewMode::List => "List".to_owned(),
            },
            SettingsRowId::ShowHidden => on_off(context.preferences().show_hidden),
            SettingsRowId::Sort => context.preferences().sort.label().to_owned(),
            SettingsRowId::SortDirection => context.preferences().direction.label().to_owned(),
            SettingsRowId::Zoom => context.preferences().zoom.to_string(),
            SettingsRowId::StatusEnabled => on_off(context.status_bar().enabled()),
            SettingsRowId::StatusAlign => context.status_bar().align().label().to_owned(),
            SettingsRowId::StatusPadding => format!("{} cells", context.status_bar().padding()),
            SettingsRowId::StatusSurface => context.status_bar().surface().label().to_owned(),
            SettingsRowId::StatusCount => context.status_bar().count().label().to_owned(),
            SettingsRowId::StatusShowSize => on_off(context.status_bar().show_size()),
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
            SettingsRowId::LogLevel => context.log_level().title().to_owned(),
            SettingsRowId::LogConsole => on_off(context.log_console()),
            SettingsRowId::WindowedRendering
            | SettingsRowId::StreamedLoading
            | SettingsRowId::Thumbnails
            | SettingsRowId::ThumbnailFileCap
            | SettingsRowId::ThumbnailCache
            | SettingsRowId::IconCache
            | SettingsRowId::ArchiveIndexCache => performance::row_value(id, context),
            SettingsRowId::SmoothScrolling => on_off(context.smooth_scrolling()),
            SettingsRowId::RestoreSession => on_off(context.restore_session()),
            SettingsRowId::ResizeEdges => on_off(context.resize_edges()),
            SettingsRowId::PersistentUndo => on_off(context.persist_undo()),
            SettingsRowId::SmoothScrollMs => {
                if context.smooth_scroll_ms() == 0 {
                    "Instant".to_owned()
                } else {
                    format!("{} ms", context.smooth_scroll_ms())
                }
            }
            SettingsRowId::NotificationDurationMs => format!("{} ms", context.notifications().duration().get()),
            SettingsRowId::NotificationVerbosity => context.notifications().verbosity().label().to_owned(),
            SettingsRowId::NotificationDesktop => context.notifications().desktop().label().to_owned(),
            SettingsRowId::NotificationPosition => context.notifications().position().label().to_owned(),
            SettingsRowId::NotificationBarStyle => context.notifications().bar_style().label().to_owned(),
            SettingsRowId::NotificationShowIcons => on_off(context.notifications().show_icons()),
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
            SettingsRowId::Animation(surface, field) => animation_text(context.animations.spec(surface).value(field)),
            // Reset, clear, and binding rows are built by their own modules;
            // this arm only keeps the match exhaustive over every row id.
            SettingsRowId::ResetDefaults | SettingsRowId::ClearCache | SettingsRowId::Binding(_) => String::new(),
            SettingsRowId::KeymapPreset => context.keys().preset().label().to_owned(),
            SettingsRowId::Fun(FunKey::PostProcessing) => context.fun().effect().label().to_owned(),
            SettingsRowId::Fun(FunKey::AnimatedEffect) => on_off(context.fun().animated()),
            SettingsRowId::Fun(FunKey::Intensity) => format!("{}%", context.fun().intensity()),
            SettingsRowId::Fun(FunKey::IconEffect) => context.fun().icon_effect().effect().label().to_owned(),
            SettingsRowId::Fun(FunKey::IconEffectIntensity) => {
                format!("{}%", context.fun().icon_effect().intensity())
            }
            SettingsRowId::Fun(FunKey::IconEffectDirection) => {
                context.fun().icon_effect().direction().as_str().to_owned()
            }
            SettingsRowId::Fun(FunKey::IconEffectSpread) => format!("{}%", context.fun().icon_effect().spread()),
            SettingsRowId::Fun(FunKey::IconEffectBlock) => format!("{} px", context.fun().icon_effect().block()),
            SettingsRowId::Fun(FunKey::IconEffectRainbow) => on_off(context.fun().icon_effect().rainbow()),
        }
    }
}

/// One animation field's display text.
fn animation_text(value: AnimationValue) -> String {
    match value {
        AnimationValue::Enabled(value) | AnimationValue::Exit(value) => on_off(value),
        AnimationValue::Fade(value) | AnimationValue::Stagger(value) => format!("{value}%"),
        AnimationValue::Slide(value) => format!("{value} cells"),
        AnimationValue::Ms(value) => format!("{value} ms"),
        AnimationValue::SlideDir(value) => value.as_str().to_owned(),
        AnimationValue::Ease(value) => value.as_str().to_owned(),
    }
}

/// Build the validated adjustment for one animation row.
pub(super) fn animation_adjustment(
    model: &SettingsModel,
    surface: AnimationSurface,
    field: AnimationField,
    direction: SettingDirection,
    context: &SettingsContext,
) -> SettingsAdjustment {
    let value = adjust_animation(context.animations.spec(surface), field, direction);
    let key = crate::config::AnimationKey::new(surface, field);
    SettingsAdjustment {
        settings: model.settings.clone(),
        change: crate::config::writer::ConfigChange::Animation(key, value),
    }
}

/// Step one animation field and return its next value.
///
/// The cycle bounds are practical editing ranges, not validation limits: a
/// typed config can still hold any value the schema accepts.
fn adjust_animation(spec: AnimationSpec, field: AnimationField, direction: SettingDirection) -> AnimationValue {
    match field {
        AnimationField::Enabled => AnimationValue::Enabled(!spec.enabled()),
        AnimationField::Fade => {
            AnimationValue::Fade(u8::try_from(step_size(u16::from(spec.fade()), (0, 100), 10, direction)).unwrap_or(0))
        }
        AnimationField::Stagger => AnimationValue::Stagger(
            u8::try_from(step_size(u16::from(spec.stagger()), (0, 100), 10, direction)).unwrap_or(0),
        ),
        AnimationField::Slide => AnimationValue::Slide(step_size(spec.slide(), (0, 32), 1, direction)),
        AnimationField::Ms => AnimationValue::Ms(step_size(spec.ms(), (0, 10000), 100, direction)),
        AnimationField::Exit => AnimationValue::Exit(!spec.exit()),
        AnimationField::SlideDir => {
            let choices = [SlideDir::Left, SlideDir::Right, SlideDir::Up, SlideDir::Down];
            let index = choices.iter().position(|choice| *choice == spec.slide_dir()).unwrap_or(0);
            AnimationValue::SlideDir(
                choices
                    .get(next_index(index, choices.len(), direction).unwrap_or(0))
                    .copied()
                    .unwrap_or(SlideDir::Right),
            )
        }
        AnimationField::Ease => {
            let index = Ease::ALL.iter().position(|choice| *choice == spec.ease()).unwrap_or(0);
            AnimationValue::Ease(
                Ease::ALL
                    .get(next_index(index, Ease::ALL.len(), direction).unwrap_or(0))
                    .copied()
                    .unwrap_or(Ease::OutQuad),
            )
        }
    }
}

/// Build the validated adjustment for one post-processing row.
///
/// The effect cycles through every choice and wraps. Intensity steps by ten
/// and wraps at both ends, like every other bounded size row.
pub(super) fn fun_adjustment(
    model: &SettingsModel,
    key: FunKey,
    direction: SettingDirection,
    context: &SettingsContext,
) -> SettingsAdjustment {
    let settings = context.fun();
    let change = match key {
        FunKey::PostProcessing => {
            let current = PostEffect::ALL.iter().position(|effect| *effect == settings.effect()).unwrap_or(0);
            let index = next_index(current, PostEffect::ALL.len(), direction).unwrap_or(0);
            FunChange::PostProcessing(PostEffect::ALL.get(index).copied().unwrap_or_default())
        }
        FunKey::AnimatedEffect => FunChange::AnimatedEffect(!settings.animated()),
        FunKey::Intensity => {
            let stepped = step_size(u16::from(settings.intensity()), FUN_INTENSITY_RANGE, 10, direction);
            FunChange::Intensity(u8::try_from(stepped).unwrap_or(FUN_INTENSITY_DEFAULT))
        }
        FunKey::IconEffect => {
            let current =
                IconEffect::ALL.iter().position(|effect| *effect == settings.icon_effect().effect()).unwrap_or(0);
            let index = next_index(current, IconEffect::ALL.len(), direction).unwrap_or(0);
            FunChange::IconEffect(IconEffect::ALL.get(index).copied().unwrap_or_default())
        }
        FunKey::IconEffectIntensity => {
            let stepped =
                step_size(u16::from(settings.icon_effect().intensity()), ICON_EFFECT_INTENSITY_RANGE, 10, direction);
            FunChange::IconEffectIntensity(u8::try_from(stepped).unwrap_or(ICON_EFFECT_INTENSITY_DEFAULT))
        }
        FunKey::IconEffectDirection => {
            let current = IconEffectDirection::ALL
                .iter()
                .position(|direction| *direction == settings.icon_effect().direction())
                .unwrap_or(0);
            let index = next_index(current, IconEffectDirection::ALL.len(), direction).unwrap_or(0);
            FunChange::IconEffectDirection(IconEffectDirection::ALL.get(index).copied().unwrap_or_default())
        }
        FunKey::IconEffectSpread => {
            let stepped = step_size(u16::from(settings.icon_effect().spread()), ICON_EFFECT_SPREAD_RANGE, 5, direction);
            FunChange::IconEffectSpread(u8::try_from(stepped).unwrap_or(ICON_EFFECT_SPREAD_DEFAULT))
        }
        FunKey::IconEffectBlock => {
            let stepped = step_size(u16::from(settings.icon_effect().block()), ICON_EFFECT_BLOCK_RANGE, 1, direction);
            FunChange::IconEffectBlock(u8::try_from(stepped).unwrap_or(ICON_EFFECT_BLOCK_DEFAULT))
        }
        FunKey::IconEffectRainbow => FunChange::IconEffectRainbow(!settings.icon_effect().rainbow()),
    };
    SettingsAdjustment { settings: model.settings.clone(), change: crate::config::writer::ConfigChange::Fun(change) }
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
    /// The global byte-size display units row.
    SizeUnits,
    /// The modal scrim style row.
    ScrimStyle,
    /// The modal scrim strength row.
    ScrimStrength,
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
    /// Whether the places sidebar is shown.
    SidebarEnabled,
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
    /// The sidebar drive free-space row.
    ShowFreeSpace,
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
    /// How a Markdown preview is mounted.
    PreviewMarkdownStyle,
    /// What the preview header shows.
    PreviewInfo,
    /// Whether the preview header details line is shown.
    PreviewInfoDetails,
    /// Whether the preview header divider is shown.
    PreviewDivider,
    /// How a multi-entry preview shows its entries.
    PreviewEntryStyle,
    /// Whether the counts above a folder tree are shown.
    PreviewFolderSummary,
    /// The branch connector style of a folder tree.
    PreviewTreeStyle,
    /// Whether folder tree branch connectors take their entry's color.
    PreviewTreeConnectorColor,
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
    /// Whether the tab strip is forced visible with one tab.
    TabBar,
    /// Whether two file panes are shown side by side.
    DualPane,
    /// The file view: grid or list.
    FileView,
    /// Whether dotfiles are shown.
    ShowHidden,
    /// The file sort mode.
    Sort,
    /// The file sort direction.
    SortDirection,
    /// The grid zoom level.
    Zoom,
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
    /// How much detail the diagnostic log keeps.
    LogLevel,
    /// Whether the log console opens at startup.
    LogConsole,
    /// Whether only the visible rows are mounted.
    WindowedRendering,
    /// Whether directory pages and search hits paint as they arrive.
    StreamedLoading,
    /// Whether wheel and focus scrolls glide.
    SmoothScrolling,
    /// The drain budget for one scroll burst.
    SmoothScrollMs,
    /// Whether the last session is restored on startup.
    RestoreSession,
    /// Whether the region edges show their drag handles.
    ResizeEdges,
    /// Whether undo and redo survive a restart.
    PersistentUndo,
    /// The toast duration.
    NotificationDurationMs,
    /// Which plain-toast levels are shown.
    NotificationVerbosity,
    /// The desktop-notice policy.
    NotificationDesktop,
    /// The toast stack corner.
    NotificationPosition,
    /// The progress bar glyph pair.
    NotificationBarStyle,
    /// Whether the level icon column is shown.
    NotificationShowIcons,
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
    /// One animation field of one surface.
    Animation(AnimationSurface, AnimationField),
    /// One post-processing field.
    Fun(FunKey),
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

#[cfg(test)]
mod tests {
    use super::{AnimationField, AnimationSurface, AnimationValue, SettingDirection, adjust_animation};

    fn spec(value: AnimationValue) -> crate::config::AnimationSpec {
        let mut settings = crate::config::AnimationSettings::default();
        settings.set(AnimationSurface::Files, value);
        settings.spec(AnimationSurface::Files)
    }

    fn stepped(field: AnimationField, current: AnimationValue, direction: SettingDirection) -> AnimationValue {
        adjust_animation(spec(current), field, direction)
    }

    #[test]
    fn the_terminal_enabled_animation_has_no_row() {
        use super::super::{SettingsContext, SettingsInputs, SettingsModel};
        use crate::config::schema::{ConfigKey, specs};

        let context = SettingsContext::new(SettingsInputs::default());
        let model = SettingsModel::new(crate::theme::ThemeSettings::default());
        let spec = specs()
            .find(|spec| {
                matches!(
                    spec.key,
                    ConfigKey::Animation(key)
                        if key.surface() == AnimationSurface::Terminal
                            && key.field() == AnimationField::Enabled
                )
            })
            .expect("the terminal enabled spec exists");

        assert!(model.row_for(spec, &context).is_none(), "the terminal never animates");
    }

    #[test]
    fn the_animation_step_ranges_wrap_and_keep_their_step() {
        for (field, low, mid, high, step) in [
            (
                AnimationField::Slide,
                AnimationValue::Slide(0),
                AnimationValue::Slide(10),
                AnimationValue::Slide(32),
                AnimationValue::Slide(11),
            ),
            (
                AnimationField::Ms,
                AnimationValue::Ms(0),
                AnimationValue::Ms(500),
                AnimationValue::Ms(10_000),
                AnimationValue::Ms(600),
            ),
            (
                AnimationField::Fade,
                AnimationValue::Fade(0),
                AnimationValue::Fade(50),
                AnimationValue::Fade(100),
                AnimationValue::Fade(60),
            ),
            (
                AnimationField::Stagger,
                AnimationValue::Stagger(0),
                AnimationValue::Stagger(50),
                AnimationValue::Stagger(100),
                AnimationValue::Stagger(60),
            ),
        ] {
            assert_eq!(stepped(field, high, SettingDirection::Next), low, "{field:?} wraps at the top");
            assert_eq!(stepped(field, low, SettingDirection::Previous), high, "{field:?} wraps at the bottom");
            assert_eq!(stepped(field, mid, SettingDirection::Next), step, "{field:?} moves by one step");
        }
    }
}
