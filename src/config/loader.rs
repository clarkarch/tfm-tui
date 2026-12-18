//! Read TOML config and apply each supported setting independently.

use super::browser::{BrowserView, ThumbnailFit};
use super::fallback::{display_value, fallback_for};
use super::path::{ConfigEnvironment, ConfigLocation, ConfigOrigin, quoted_path, resolve_config_path_with_warnings};
use super::schema::{ConfigKey, SettingValue, key, validate};
use super::scrim::{SCRIM_STRENGTH_DEFAULT, ScrimSettings, ScrimStyle};
use super::ui::{TransparentBg, UiSettings, UiStyle};
use super::warning::ConfigWarning;
use crate::icons::{IconMode, IconSettings, IconStyle, IconTransparency};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::sys;
use crate::theme::{ResolvedMode, ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};
use rustix::io::Errno;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::str::Utf8Error;
use toml::Value;

/// One immutable config snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// The validated theme settings.
    pub theme: ThemeSettings,
    /// The validated interface settings.
    pub ui: UiSettings,
    /// The validated places sidebar settings.
    pub sidebar: super::sidebar::SidebarSettings,
    /// The validated icon presentation settings.
    pub icons: IconSettings,
    /// The validated file-view preferences.
    pub browser: super::browser::BrowserSettings,
    /// The validated interaction thresholds.
    pub behavior: super::behavior::BehaviorSettings,
    /// The validated preview pane settings.
    pub preview: super::preview::PreviewSettings,
    /// The validated embedded-terminal settings.
    pub terminal: super::terminal::TerminalSettings,
    /// The validated status bar settings.
    pub status_bar: super::status_bar::StatusBarSettings,
    /// The validated diagnostics settings.
    pub advanced: super::advanced::AdvancedSettings,
    /// The validated performance settings.
    pub performance: super::performance::PerformanceSettings,
    /// The validated keybinding configuration.
    pub keys: crate::keys::config::KeyConfig,
    /// The validated notification settings.
    pub notifications: super::notification::NotificationSettings,
    /// The validated right-click menu document.
    pub context_menu: super::context_menu::ContextMenuSettings,
}

/// The loaded config, its source, and any non-fatal warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedConfig {
    /// The validated config snapshot.
    pub config: Config,
    /// The selected file and its source.
    pub location: ConfigLocation,
    /// The complete warning list in deterministic path order.
    pub warnings: Vec<ConfigWarning>,
}

/// Explain why tfm could not load a config file.
#[derive(Debug)]
pub enum ConfigError {
    /// The config path could not be resolved.
    Resolve(super::path::ConfigPathError),
    /// A config file selected by the user does not exist.
    Missing {
        /// The missing path.
        path: PathBuf,
        /// The source that selected the path.
        origin: ConfigOrigin,
    },
    /// The config path exists but is not a regular file.
    NotRegularFile {
        /// The selected path.
        path: PathBuf,
    },
    /// The config file could not be read.
    Read {
        /// The selected path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The config file is not valid UTF-8.
    Utf8 {
        /// The selected path.
        path: PathBuf,
        /// The UTF-8 error.
        source: Utf8Error,
    },
    /// The config file is larger than the read cap.
    TooLarge {
        /// The selected path.
        path: PathBuf,
        /// The byte cap that stopped the read.
        cap: usize,
    },
    /// The config file is not valid TOML.
    Parse {
        /// The selected path.
        path: PathBuf,
        /// The TOML parser error.
        source: toml::de::Error,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resolve(error) => write!(formatter, "couldn't find the settings file: {error}"),
            Self::Missing { path, .. } => {
                write!(formatter, "couldn't load settings from {}: the file doesn't exist", quoted_path(path))
            }
            Self::NotRegularFile { path } => {
                write!(formatter, "couldn't load settings from {}: it isn't a file", quoted_path(path))
            }
            Self::Read { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
            Self::Utf8 { path, source } => {
                write!(formatter, "couldn't read settings {}: invalid UTF-8: {source}", quoted_path(path))
            }
            Self::TooLarge { path, cap } => write!(formatter, "couldn't read {}: over {cap} bytes", quoted_path(path)),
            Self::Parse { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Resolve(error) => Some(error),
            Self::Missing { .. } | Self::NotRegularFile { .. } | Self::TooLarge { .. } => None,
            Self::Read { source, .. } => Some(source),
            Self::Utf8 { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
        }
    }
}

/// Load the config selected by the current process environment.
///
/// # Errors
///
/// Return [`ConfigError`] when the path cannot be resolved, the selected file
/// cannot be read, or its contents are not valid UTF-8 TOML.
pub fn load_startup(command_line: Option<&Path>) -> Result<LoadedConfig, ConfigError> {
    load_with_environment(command_line, &ConfigEnvironment::from_process())
}

/// Read one config file to a capped string, mapping failures to config errors.
fn read_config_text(path: &Path) -> Result<String, ConfigError> {
    let fd = sys::file::open_read(path)
        .map_err(|error| ConfigError::Read { path: path.to_path_buf(), source: io::Error::from(error) })?;
    let read = sys::file::read_to_string_capped(&fd, sys::file::CONFIG_READ_MAX).map_err(|error| match error {
        sys::file::ReadTextError::Syscall(error) => {
            ConfigError::Read { path: path.to_path_buf(), source: io::Error::from(error) }
        }
        sys::file::ReadTextError::Utf8(error) => {
            ConfigError::Utf8 { path: path.to_path_buf(), source: error.utf8_error() }
        }
    })?;
    if read.truncated {
        return Err(ConfigError::TooLarge { path: path.to_path_buf(), cap: sys::file::CONFIG_READ_MAX });
    }
    Ok(read.text)
}

/// Load config with an injected environment snapshot.
///
/// A missing default file uses defaults. A missing command-line or environment
/// file is an error.
///
/// # Errors
///
/// Return [`ConfigError`] when the path cannot be resolved, the selected file
/// cannot be read, or its contents are not valid UTF-8 TOML.
pub fn load_with_environment(
    command_line: Option<&Path>,
    environment: &ConfigEnvironment,
) -> Result<LoadedConfig, ConfigError> {
    let (location, path_warnings) =
        resolve_config_path_with_warnings(command_line, environment).map_err(ConfigError::Resolve)?;
    let mut warnings: Vec<ConfigWarning> = path_warnings
        .into_iter()
        .map(|warning| ConfigWarning::InvalidValue {
            setting: "XDG_CONFIG_HOME".to_owned(),
            value: quoted_path(&match &warning {
                super::path::ConfigPathWarning::RelativeXdgConfigHome { path } => path.clone(),
            }),
            expected: "an absolute path".to_owned(),
            fallback: "HOME/.config".to_owned(),
        })
        .collect();
    let stat = match sys::stat::stat(&location.path) {
        Ok(stat) => stat,
        Err(error) if error == Errno::NOENT && location.origin == ConfigOrigin::Default => {
            return Ok(LoadedConfig { config: Config::default(), location, warnings });
        }
        Err(error) if error == Errno::NOENT => {
            return Err(ConfigError::Missing { path: location.path, origin: location.origin });
        }
        Err(error) => return Err(ConfigError::Read { path: location.path, source: io::Error::from(error) }),
    };

    if !sys::stat::is_file(&stat) {
        return Err(ConfigError::NotRegularFile { path: location.path });
    }

    let text = read_config_text(&location.path)?;
    let table =
        text.parse::<toml::Table>().map_err(|source| ConfigError::Parse { path: location.path.clone(), source })?;
    let (config, document_warnings) = apply_document(&table);
    warnings.extend(document_warnings);
    warnings.sort_by(|first, second| first.setting_path().cmp(second.setting_path()));
    Ok(LoadedConfig { config, location, warnings })
}

/// Read and validate one already-selected config location.
///
/// The live watcher uses this after the file's stat changes.
///
/// # Errors
///
/// The same read, UTF-8, size, and parse failures as startup.
pub(crate) fn load_selected(location: &ConfigLocation) -> Result<LoadedConfig, ConfigError> {
    let stat = sys::stat::stat(&location.path)
        .map_err(|error| ConfigError::Read { path: location.path.clone(), source: io::Error::from(error) })?;
    if !sys::stat::is_file(&stat) {
        return Err(ConfigError::NotRegularFile { path: location.path.clone() });
    }
    let text = read_config_text(&location.path)?;
    let table =
        text.parse::<toml::Table>().map_err(|source| ConfigError::Parse { path: location.path.clone(), source })?;
    let (config, mut warnings) = apply_document(&table);
    warnings.sort_by(|first, second| first.setting_path().cmp(second.setting_path()));
    Ok(LoadedConfig { config, location: location.clone(), warnings })
}

#[derive(Default)]
struct BrowserLoading {
    view: Option<BrowserView>,
    show_hidden: Option<bool>,
    sort: Option<crate::browser::SortMode>,
    direction: Option<crate::browser::SortDirection>,
    zoom: Option<i8>,
    layout: crate::browser::geometry::BrowserLayout,
    type_to_search: Option<bool>,
    search_arrow_navigation: Option<bool>,
    recursive_search: Option<bool>,
    match_highlight: Option<bool>,
    hidden_muted: Option<bool>,
    folder_icons: Option<bool>,
    thumbnail_fit: Option<ThumbnailFit>,
    view_invalid: Option<(String, String, String)>,
    type_to_search_invalid: Option<(String, String, String)>,
}

#[derive(Default)]
struct EntryBuckets {
    theme: Vec<(ConfigKey, String, Value)>,
    ui: Vec<(ConfigKey, String, Value)>,
    sidebar: Vec<(ConfigKey, String, Value)>,
    file_view: Vec<(ConfigKey, String, Value)>,
    behavior: Vec<(ConfigKey, String, Value)>,
    preview: Vec<(ConfigKey, String, Value)>,
    terminal: Vec<(ConfigKey, String, Value)>,
    status_bar: Vec<(ConfigKey, String, Value)>,
    advanced: Vec<(ConfigKey, String, Value)>,
    performance: Vec<(ConfigKey, String, Value)>,
    notifications: Vec<(ConfigKey, String, Value)>,
    keys: Vec<(ConfigKey, String, Value)>,
    context_menu: Vec<(ConfigKey, String, Value)>,
    context_document: Option<super::context_menu::ContextMenuSettings>,
}

/// The bucket one config key routes into.
fn bucket_for(buckets: &mut EntryBuckets, config_key: ConfigKey) -> &mut Vec<(ConfigKey, String, Value)> {
    match config_key {
        ConfigKey::ThemeName | ConfigKey::ThemeMode | ConfigKey::ThemeOverride(_) => &mut buckets.theme,
        ConfigKey::UiStyle
        | ConfigKey::TransparentBg
        | ConfigKey::ScrimStyle
        | ConfigKey::ScrimStrength
        | ConfigKey::IconStyle
        | ConfigKey::IconTransparency
        | ConfigKey::IconMode => &mut buckets.ui,
        ConfigKey::Sidebar(_) => &mut buckets.sidebar,
        ConfigKey::FileView(_) => &mut buckets.file_view,
        ConfigKey::Behavior(_) => &mut buckets.behavior,
        ConfigKey::Preview(_) => &mut buckets.preview,
        ConfigKey::Terminal(_) => &mut buckets.terminal,
        ConfigKey::StatusBar(_) => &mut buckets.status_bar,
        ConfigKey::Advanced(_) => &mut buckets.advanced,
        ConfigKey::Performance(_) => &mut buckets.performance,
        ConfigKey::Notification(_) => &mut buckets.notifications,
        ConfigKey::ContextMenu(_) => &mut buckets.context_menu,
        ConfigKey::KeymapPreset | ConfigKey::Binding(_) => &mut buckets.keys,
    }
}

/// Route one section's entries into their domain buckets, warning on legacy
/// moves, unknown keys, and non-table sections.
///
/// Entries carry the setting path as written, so warnings name the section
/// the user's file actually contains. Legacy entries lose to an already
/// collected current-section entry: the surface section wins duplicates.
fn collect_section(section: &str, value: &Value, buckets: &mut EntryBuckets, warnings: &mut Vec<ConfigWarning>) {
    let legacy_section = matches!(section, "theme" | "ui" | "browser");
    let current = matches!(
        section,
        "appearance"
            | "file-view"
            | "sidebar"
            | "preview"
            | "terminal"
            | "behavior"
            | "status-bar"
            | "advanced"
            | "performance"
            | "notifications"
            | "keys"
            | "context-menu"
    );
    if !legacy_section && !current {
        if value.is_table() {
            warnings.push(ConfigWarning::UnsupportedSection { section: section.to_owned() });
        } else {
            warnings.push(ConfigWarning::UnknownSetting { setting: section.to_owned() });
        }
        return;
    }
    let Some(entries) = value.as_table() else {
        warnings.push(ConfigWarning::InvalidValue {
            setting: section.to_owned(),
            value: display_value(value),
            expected: "a table".to_owned(),
            fallback: "the defaults for that section".to_owned(),
        });
        return;
    };
    let mut entries: Vec<_> = entries.iter().collect();
    entries.sort_by(|first, second| first.0.cmp(second.0));
    if section == "context-menu" {
        buckets.context_document = Some(super::context_menu::ContextMenuSettings::from_toml(value));
    }
    for (toml_key, value) in entries {
        if section == "context-menu" && toml_key == "show-only-this" {
            warnings.push(ConfigWarning::InvalidValue {
                setting: format!("{section}.{toml_key}"),
                value: display_value(value),
                expected: "a removed setting".to_owned(),
                fallback: "ignored".to_owned(),
            });
            continue;
        }
        if section == "context-menu"
            && matches!(
                toml_key.as_str(),
                "layout"
                    | "submenu"
                    | "command"
                    | "enabled"
                    | "show-icons"
                    | "show-shortcuts"
                    | "label-counts"
                    | "show-header"
                    | "show-customize-row"
                    | "type-ahead"
                    | "animate-reorder"
                    | "reorder-ms"
            )
        {
            // The document parser owns the tables; behavior keys still route
            // through the schema below.
            if matches!(toml_key.as_str(), "layout" | "submenu" | "command") {
                continue;
            }
        }
        let (config_key, moved) = if legacy_section {
            let Some(config_key) = super::schema::legacy_key(section, toml_key) else {
                warnings.push(ConfigWarning::UnknownSetting { setting: format!("{section}.{toml_key}") });
                continue;
            };
            (config_key, true)
        } else if let Some(config_key) = key(section, toml_key) {
            (config_key, false)
        } else {
            // A key can move out of a current section too, such as
            // `[appearance] thumbnail-fit` now living in `[file-view]`.
            let Some(config_key) = super::schema::legacy_key(section, toml_key) else {
                warnings.push(ConfigWarning::UnknownSetting { setting: format!("{section}.{toml_key}") });
                continue;
            };
            (config_key, true)
        };
        let bucket = bucket_for(buckets, config_key);
        if moved {
            if bucket.iter().any(|(owned, _, _)| *owned == config_key) {
                continue;
            }
            warnings.push(ConfigWarning::MovedSetting {
                from: format!("{section}.{toml_key}"),
                to: format!("{}.{}", super::schema::section_of(config_key), super::schema::toml_key_of(config_key)),
            });
        }
        bucket.push((config_key, format!("{section}.{toml_key}"), value.clone()));
    }
}

#[allow(clippy::too_many_lines, reason = "one exhaustive load pass keeps every domain default and warning together")]
fn apply_document(table: &toml::Table) -> (Config, Vec<ConfigWarning>) {
    let mut name = None;
    let mut mode = None;
    let mut overrides = ThemeOverrides::default();
    let mut ui = UiLoading::default();
    let mut sidebar = SidebarLoading::default();
    let mut browser = BrowserLoading::default();
    let mut behavior = BehaviorLoading::default();
    let mut preview = PreviewLoading::default();
    let mut terminal = TerminalLoading::default();
    let mut status_bar = StatusBarLoading::default();
    let mut advanced = AdvancedLoading::default();
    let mut performance = PerformanceLoading::default();
    let mut notifications = NotificationLoading::default();
    let mut context_menu = ContextMenuLoading::default();
    let mut key_preset = None;
    let mut key_overrides = Vec::new();
    let mut warnings = Vec::new();

    let mut buckets = EntryBuckets::default();
    let mut sections: Vec<_> = table.iter().collect();
    sections.sort_by(|first, second| first.0.cmp(second.0));
    // Current sections first so a duplicate key in a legacy section loses.
    for (section, value) in
        sections.iter().filter(|(section, _)| !matches!(section.as_str(), "theme" | "ui" | "browser"))
    {
        collect_section(section, value, &mut buckets, &mut warnings);
    }
    for (section, value) in
        sections.iter().filter(|(section, _)| matches!(section.as_str(), "theme" | "ui" | "browser"))
    {
        collect_section(section, value, &mut buckets, &mut warnings);
    }

    apply_theme(&buckets.theme, &mut name, &mut mode, &mut overrides, &mut warnings);
    apply_ui(&buckets.ui, &mut ui, &mut warnings);
    apply_sidebar(&buckets.sidebar, &mut sidebar, &mut warnings);
    apply_browser(&buckets.file_view, &mut browser, &mut warnings);
    apply_behavior(&buckets.behavior, &mut behavior, &mut warnings);
    apply_preview(&buckets.preview, &mut preview, &mut warnings);
    apply_terminal(&buckets.terminal, &mut terminal, &mut warnings);
    apply_status_bar(&buckets.status_bar, &mut status_bar, &mut warnings);
    apply_advanced(&buckets.advanced, &mut advanced, &mut warnings);
    apply_performance(&buckets.performance, &mut performance, &mut warnings);
    apply_notification(&buckets.notifications, &mut notifications, &mut warnings);
    apply_context_menu(&buckets.context_menu, &mut context_menu, &mut warnings);
    apply_keys(&buckets.keys, &mut key_preset, &mut key_overrides, &mut warnings);

    let preset = key_preset.unwrap_or_default();
    let view = browser.view.unwrap_or_else(|| preset.browser_view());
    if let Some((setting, value, expected)) = browser.view_invalid.take() {
        warnings.push(ConfigWarning::InvalidValue {
            setting,
            value,
            expected,
            fallback: format!("'{}'", preset.browser_view().as_str()),
        });
    }
    if let Some((setting, value, expected)) = browser.type_to_search_invalid.take() {
        warnings.push(ConfigWarning::InvalidValue {
            setting,
            value,
            expected,
            fallback: (!preset.disables_type_to_search()).to_string(),
        });
    }

    (
        Config {
            theme: ThemeSettings::new(name.unwrap_or_default(), mode.unwrap_or_default(), overrides),
            ui: UiSettings::new(ui.style.unwrap_or_default(), ui.transparent_bg.unwrap_or_default()).with_scrim(
                ScrimSettings::new(
                    ui.scrim_style.unwrap_or_default(),
                    ui.scrim_strength.unwrap_or(SCRIM_STRENGTH_DEFAULT),
                ),
            ),
            sidebar: super::sidebar::SidebarSettings::new(
                sidebar.width.unwrap_or(crate::config::SIDEBAR_WIDTH_DEFAULT),
                sidebar.title.unwrap_or_default(),
                sidebar.section_titles.unwrap_or(false),
                sidebar.title_position.unwrap_or_default(),
                crate::places::SectionVisibility::new(
                    crate::places::GroupVisibility::from_bool(sidebar.show_recent.unwrap_or(true)),
                    crate::places::GroupVisibility::from_bool(sidebar.show_starred.unwrap_or(true)),
                    crate::places::GroupVisibility::from_bool(sidebar.show_trash.unwrap_or(true)),
                    crate::places::GroupVisibility::from_bool(sidebar.show_user_dirs.unwrap_or(true)),
                    crate::places::GroupVisibility::from_bool(sidebar.show_bookmarks.unwrap_or(true)),
                    crate::places::GroupVisibility::from_bool(sidebar.show_devices.unwrap_or(true)),
                ),
                sidebar.folder_icons.unwrap_or(true),
            ),
            icons: IconSettings::new(
                ui.icon_style.unwrap_or_default(),
                ui.icon_transparency.unwrap_or_default(),
                ui.icon_mode.unwrap_or_default(),
            ),
            browser: super::browser::BrowserSettings::new(
                browser.show_hidden.unwrap_or_default(),
                browser.sort.unwrap_or_default(),
                browser.direction.unwrap_or_default(),
                browser.zoom.unwrap_or_default(),
                view,
                browser.layout,
                browser.type_to_search.unwrap_or_else(|| !preset.disables_type_to_search()),
                browser.search_arrow_navigation.unwrap_or(true),
                browser.recursive_search.unwrap_or_default(),
                browser.match_highlight.unwrap_or(true),
                browser.hidden_muted.unwrap_or(true),
                browser.folder_icons.unwrap_or(true),
                browser.thumbnail_fit.unwrap_or_default(),
            ),
            behavior: super::behavior::BehaviorSettings::new(
                behavior.double_click_ms.unwrap_or(crate::config::DOUBLE_CLICK_MS_DEFAULT),
                behavior.drag_threshold_cells.unwrap_or(crate::config::DRAG_THRESHOLD_CELLS_DEFAULT),
                behavior.loading_delay_ms.unwrap_or(crate::config::LOADING_DELAY_MS_DEFAULT),
                behavior.wheel_step.unwrap_or(crate::config::WHEEL_STEP_DEFAULT),
                behavior.smooth_scrolling.unwrap_or(crate::config::SMOOTH_SCROLLING_DEFAULT),
                behavior.smooth_scroll_ms.unwrap_or(crate::config::SMOOTH_SCROLL_MS_DEFAULT),
            ),
            preview: super::preview::PreviewSettings::new(
                preview.width.unwrap_or(crate::config::PREVIEW_WIDTH_DEFAULT),
                preview.enabled.unwrap_or_default(),
                preview.wrap.unwrap_or_default(),
                preview.line_numbers.unwrap_or(false),
                preview.info.unwrap_or_default(),
                preview.info_details.unwrap_or_default(),
                preview.divider.unwrap_or(false),
                preview.folder_style.unwrap_or_default(),
                preview.folder_summary.unwrap_or(false),
                preview.tree_style.unwrap_or_default(),
                preview.tree_connector_color.unwrap_or(false),
                preview.folder_icons.unwrap_or(true),
            ),
            terminal: super::terminal::TerminalSettings::new(
                terminal.height.unwrap_or(crate::config::TERMINAL_HEIGHT_DEFAULT),
                terminal.scrollback_mb.unwrap_or(crate::config::TERMINAL_SCROLLBACK_MB_DEFAULT),
                terminal.theme_sync.unwrap_or(true),
                terminal.keep_open_on_exit.unwrap_or(false),
                terminal.paste_on_drop.unwrap_or(true),
                terminal.open_at_home.unwrap_or(false),
                terminal.shell.unwrap_or_default(),
                terminal.inside_file_view.unwrap_or(true),
            ),
            status_bar: super::status_bar::StatusBarSettings::new(
                status_bar.enabled.unwrap_or(true),
                status_bar.align.unwrap_or_default(),
                status_bar.padding.unwrap_or(crate::config::STATUS_PADDING_DEFAULT),
                status_bar.surface.unwrap_or_default(),
                status_bar.count.unwrap_or_default(),
                status_bar.show_size.unwrap_or(true),
                status_bar.size_format.unwrap_or_default(),
                status_bar.show_hidden.unwrap_or_default(),
                status_bar.show_breakdown.unwrap_or_default(),
                status_bar.show_sort.unwrap_or_default(),
                status_bar.show_view.unwrap_or_default(),
                status_bar.click.unwrap_or_default(),
                status_bar.position.unwrap_or_default(),
                status_bar.transient.unwrap_or(true),
                status_bar.transient_ms.unwrap_or(crate::config::TRANSIENT_MS_DEFAULT),
                status_bar.transient_navigation.unwrap_or(true),
            ),
            advanced: super::advanced::AdvancedSettings::new(
                advanced.overlay.unwrap_or_default(),
                advanced.corner.unwrap_or_default(),
            ),
            performance: super::performance::PerformanceSettings::new(
                performance.windowed_rendering.unwrap_or(crate::config::WINDOWED_RENDERING_DEFAULT),
                performance.streamed_loading.unwrap_or(crate::config::STREAMED_LOADING_DEFAULT),
                performance.thumbnails.unwrap_or(crate::config::THUMBNAILS_DEFAULT),
                performance.thumbnail_file_cap.unwrap_or(crate::config::THUMBNAIL_FILE_CAP_DEFAULT_MIB),
                performance.thumbnail_cache.unwrap_or(crate::config::THUMBNAIL_CACHE_DEFAULT),
                performance.icon_cache.unwrap_or(crate::config::ICON_CACHE_DEFAULT),
                performance.archive_index_cache.unwrap_or(crate::config::ARCHIVE_INDEX_CACHE_DEFAULT),
            ),
            keys: crate::keys::config::KeyConfig::new(preset, key_overrides),
            notifications: super::notification::NotificationSettings::new(
                notifications.duration_ms.unwrap_or(crate::config::NOTIFICATION_DURATION_DEFAULT),
                notifications.desktop.unwrap_or_default(),
                notifications.animation.unwrap_or(crate::config::NOTIFICATION_ANIMATION_DEFAULT),
            )
            .with_presentation(
                notifications.verbosity.unwrap_or(super::notification::NOTIFICATION_VERBOSITY_DEFAULT),
                notifications.position.unwrap_or(super::notification::TOAST_POSITION_DEFAULT),
                notifications.bar_style.unwrap_or(super::notification::BAR_STYLE_DEFAULT),
                notifications.show_icons.unwrap_or(super::notification::SHOW_ICONS_DEFAULT),
            ),
            context_menu: {
                let mut document = buckets.context_document.clone().unwrap_or_default();
                if let Some(value) = context_menu.enabled {
                    document.set_enabled(value);
                }
                if let Some(value) = context_menu.show_icons {
                    document.set_show_icons(value);
                }
                if let Some(value) = context_menu.show_shortcuts {
                    document.set_show_shortcuts(value);
                }
                if let Some(value) = context_menu.label_counts {
                    document.set_label_counts(value);
                }
                if let Some(value) = context_menu.show_header {
                    document.set_show_header(value);
                }
                if let Some(value) = context_menu.show_customize_row {
                    document.set_show_customize_row(value);
                }
                if let Some(value) = context_menu.type_ahead {
                    document.set_type_ahead(value);
                }
                if let Some(value) = context_menu.animate_reorder {
                    document.set_animate_reorder(value);
                }
                if let Some(value) = context_menu.reorder_ms {
                    document.set_reorder_ms(value);
                }
                for warning in document.warnings() {
                    warnings.push(ConfigWarning::InvalidValue {
                        setting: warning.setting.clone(),
                        value: warning.value.clone(),
                        expected: warning.expected.clone(),
                        fallback: warning.fallback.clone(),
                    });
                }
                document
            },
        },
        warnings,
    )
}

/// The interaction thresholds still being loaded from `[behavior]`.
#[derive(Default)]
struct BehaviorLoading {
    double_click_ms: Option<u16>,
    drag_threshold_cells: Option<u16>,
    loading_delay_ms: Option<u16>,
    wheel_step: Option<u16>,
    smooth_scrolling: Option<bool>,
    smooth_scroll_ms: Option<u16>,
}

/// The preview settings still being loaded from `[preview]`.
#[derive(Default)]
struct PreviewLoading {
    width: Option<u16>,
    enabled: Option<bool>,
    wrap: Option<crate::browser::geometry::WrapMode>,
    line_numbers: Option<bool>,
    info: Option<super::preview::InfoMode>,
    info_details: Option<bool>,
    divider: Option<bool>,
    folder_style: Option<super::preview::FolderStyle>,
    folder_summary: Option<bool>,
    tree_style: Option<super::preview::TreeStyle>,
    tree_connector_color: Option<bool>,
    folder_icons: Option<bool>,
}

/// The embedded-terminal settings still being loaded from `[terminal]`.
#[derive(Default)]
struct TerminalLoading {
    height: Option<u16>,
    inside_file_view: Option<bool>,
    scrollback_mb: Option<u16>,
    theme_sync: Option<bool>,
    keep_open_on_exit: Option<bool>,
    paste_on_drop: Option<bool>,
    open_at_home: Option<bool>,
    shell: Option<String>,
}

/// The status bar settings still being loaded from `[status-bar]`.
#[derive(Default)]
struct StatusBarLoading {
    enabled: Option<bool>,
    align: Option<super::status_bar::Alignment>,
    padding: Option<u16>,
    surface: Option<super::status_bar::StatusSurface>,
    count: Option<super::status_bar::CountStyle>,
    show_size: Option<bool>,
    size_format: Option<super::status_bar::SizeFormat>,
    show_hidden: Option<bool>,
    show_breakdown: Option<bool>,
    show_sort: Option<bool>,
    show_view: Option<bool>,
    click: Option<super::status_bar::StatusClick>,
    position: Option<super::status_bar::BarPosition>,
    transient: Option<bool>,
    transient_ms: Option<u16>,
    transient_navigation: Option<bool>,
}

/// The diagnostics settings still being loaded from `[advanced]`.
#[derive(Default)]
struct AdvancedLoading {
    overlay: Option<bool>,
    corner: Option<super::advanced::OverlayCorner>,
}

/// The performance settings still being loaded from `[performance]`.
#[derive(Default)]
struct PerformanceLoading {
    windowed_rendering: Option<bool>,
    streamed_loading: Option<bool>,
    thumbnails: Option<bool>,
    thumbnail_file_cap: Option<u16>,
    thumbnail_cache: Option<crate::thumbs::CacheMode>,
    icon_cache: Option<crate::thumbs::CacheMode>,
    archive_index_cache: Option<crate::thumbs::CacheMode>,
}

/// The notification settings still being loaded from `[notifications]`.
#[derive(Default)]
struct NotificationLoading {
    duration_ms: Option<u16>,
    verbosity: Option<super::notification::NotificationVerbosity>,
    desktop: Option<super::notification::DesktopNoticePolicy>,
    position: Option<super::notification::ToastPosition>,
    bar_style: Option<super::notification::BarStyle>,
    show_icons: Option<bool>,
    animation: Option<bool>,
}

/// The context-menu behavior still being loaded from `[context-menu]`.
#[derive(Default)]
struct ContextMenuLoading {
    enabled: Option<bool>,
    show_icons: Option<bool>,
    show_shortcuts: Option<bool>,
    label_counts: Option<bool>,
    show_header: Option<bool>,
    show_customize_row: Option<bool>,
    type_ahead: Option<bool>,
    animate_reorder: Option<bool>,
    reorder_ms: Option<u16>,
}

fn apply_theme(
    entries: &[(ConfigKey, String, Value)],
    name: &mut Option<ThemeName>,
    mode: &mut Option<ThemeMode>,
    overrides: &mut ThemeOverrides,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::ThemeName(parsed)) => *name = Some(parsed),
            Ok(SettingValue::ThemeMode(parsed)) => *mode = Some(parsed),
            Ok(SettingValue::Color(color)) => {
                let ConfigKey::ThemeOverride(override_key) = config_key else {
                    warnings.push(ConfigWarning::UnknownSetting { setting });
                    continue;
                };
                if overrides.set(override_key, color).is_err() {
                    warnings.push(ConfigWarning::UnknownSetting { setting });
                }
            }
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::ThemeName => *name = Some(ThemeName::default()),
                    ConfigKey::ThemeMode => *mode = Some(ThemeMode::default()),
                    _ => {}
                }
            }
        }
    }

    if let Some((slug, palette_mode)) = overrides.matching_builtin_palette() {
        let inferred_name = ThemeName::parse(slug).ok();
        let inferred_mode = match palette_mode {
            ResolvedMode::Dark => Some(ThemeMode::Dark),
            ResolvedMode::Light => Some(ThemeMode::Light),
        };
        if name.is_none() {
            *name = inferred_name;
            if mode.is_none() {
                *mode = inferred_mode;
            }
        } else if mode.is_none() && name.as_ref().is_some_and(|selected| selected.as_str() == slug) {
            *mode = inferred_mode;
        }
        *overrides = ThemeOverrides::default();
    }
}

/// The `[appearance]` interface settings still being loaded.
#[derive(Default)]
struct UiLoading {
    style: Option<UiStyle>,
    transparent_bg: Option<TransparentBg>,
    scrim_style: Option<ScrimStyle>,
    scrim_strength: Option<u8>,
    icon_style: Option<IconStyle>,
    icon_transparency: Option<IconTransparency>,
    icon_mode: Option<IconMode>,
}

fn apply_ui(entries: &[(ConfigKey, String, Value)], ui: &mut UiLoading, warnings: &mut Vec<ConfigWarning>) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::UiStyle(parsed)) => ui.style = Some(parsed),
            Ok(SettingValue::TransparentBg(parsed)) => ui.transparent_bg = Some(parsed),
            Ok(SettingValue::ScrimStyle(parsed)) => ui.scrim_style = Some(parsed),
            Ok(SettingValue::Integer(number)) if matches!(config_key, ConfigKey::ScrimStrength) => {
                if let Ok(strength) = u8::try_from(number) {
                    ui.scrim_strength = Some(strength);
                }
            }
            Ok(SettingValue::IconStyle(parsed)) => ui.icon_style = Some(parsed),
            Ok(SettingValue::IconTransparency(parsed)) => ui.icon_transparency = Some(parsed),
            Ok(SettingValue::IconMode(parsed)) => ui.icon_mode = Some(parsed),
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::UiStyle => ui.style = Some(UiStyle::default()),
                    ConfigKey::TransparentBg => ui.transparent_bg = Some(TransparentBg::default()),
                    ConfigKey::ScrimStyle => ui.scrim_style = Some(ScrimStyle::default()),
                    ConfigKey::ScrimStrength => ui.scrim_strength = Some(SCRIM_STRENGTH_DEFAULT),
                    ConfigKey::IconStyle => ui.icon_style = Some(IconStyle::default()),
                    ConfigKey::IconTransparency => ui.icon_transparency = Some(IconTransparency::default()),
                    ConfigKey::IconMode => ui.icon_mode = Some(IconMode::default()),
                    _ => {}
                }
            }
        }
    }
}

/// The sidebar settings still being loaded from `[sidebar]`.
#[derive(Default)]
struct SidebarLoading {
    width: Option<u16>,
    title: Option<super::sidebar::SidebarTitle>,
    section_titles: Option<bool>,
    title_position: Option<super::sidebar::TitlePosition>,
    show_recent: Option<bool>,
    show_starred: Option<bool>,
    show_trash: Option<bool>,
    show_user_dirs: Option<bool>,
    show_bookmarks: Option<bool>,
    show_devices: Option<bool>,
    folder_icons: Option<bool>,
}

fn apply_sidebar(
    entries: &[(ConfigKey, String, Value)],
    sidebar: &mut SidebarLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    sidebar.width = Some(size);
                }
            }
            Ok(SettingValue::TitlePosition(parsed)) => sidebar.title_position = Some(parsed),
            Ok(SettingValue::SidebarTitle(parsed)) => sidebar.title = Some(parsed),
            Ok(SettingValue::FolderIcons(enabled)) => sidebar.folder_icons = Some(enabled),
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Sidebar(super::schema::SidebarKey::SectionTitles) => sidebar.section_titles = Some(enabled),
                ConfigKey::Sidebar(super::schema::SidebarKey::ShowRecent) => sidebar.show_recent = Some(enabled),
                ConfigKey::Sidebar(super::schema::SidebarKey::ShowStarred) => sidebar.show_starred = Some(enabled),
                ConfigKey::Sidebar(super::schema::SidebarKey::ShowTrash) => sidebar.show_trash = Some(enabled),
                ConfigKey::Sidebar(super::schema::SidebarKey::ShowUserDirs) => sidebar.show_user_dirs = Some(enabled),
                ConfigKey::Sidebar(super::schema::SidebarKey::ShowBookmarks) => sidebar.show_bookmarks = Some(enabled),
                ConfigKey::Sidebar(super::schema::SidebarKey::ShowDevices) => sidebar.show_devices = Some(enabled),
                _ => {}
            },
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

fn apply_browser(
    entries: &[(ConfigKey, String, Value)],
    browser: &mut BrowserLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::View(parsed)) => browser.view = Some(parsed),
            Ok(SettingValue::ShowHidden(parsed)) => browser.show_hidden = Some(parsed),
            Ok(SettingValue::Sort(parsed)) => browser.sort = Some(parsed),
            Ok(SettingValue::SortDirection(parsed)) => browser.direction = Some(parsed),
            Ok(SettingValue::Zoom(parsed)) => browser.zoom = Some(parsed),
            Ok(SettingValue::TypeToSearch(parsed)) => browser.type_to_search = Some(parsed),
            Ok(SettingValue::SearchArrowNavigation(parsed)) => browser.search_arrow_navigation = Some(parsed),
            Ok(SettingValue::RecursiveSearch(parsed)) => browser.recursive_search = Some(parsed),
            Ok(SettingValue::MatchHighlight(parsed)) => browser.match_highlight = Some(parsed),
            Ok(SettingValue::HiddenMuted(parsed)) => browser.hidden_muted = Some(parsed),
            Ok(SettingValue::FolderIcons(parsed)) => browser.folder_icons = Some(parsed),
            Ok(SettingValue::ThumbnailFit(parsed)) => browser.thumbnail_fit = Some(parsed),
            Ok(SettingValue::Wrap(parsed)) => {
                browser.layout = browser.layout.apply(crate::browser::geometry::LayoutChange::Wrap(parsed));
            }
            Ok(SettingValue::TruncatePosition(parsed)) => {
                browser.layout = browser.layout.apply(crate::browser::geometry::LayoutChange::Truncate(parsed));
            }
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    let change = match config_key {
                        ConfigKey::FileView(super::schema::FileViewKey::TileWidth) => {
                            Some(crate::browser::geometry::LayoutChange::TileWidth(size))
                        }
                        ConfigKey::FileView(super::schema::FileViewKey::TileHeight) => {
                            Some(crate::browser::geometry::LayoutChange::TileHeight(size))
                        }
                        ConfigKey::FileView(super::schema::FileViewKey::Gap) => {
                            Some(crate::browser::geometry::LayoutChange::Gap(size))
                        }
                        ConfigKey::FileView(super::schema::FileViewKey::IconSize) => {
                            Some(crate::browser::geometry::LayoutChange::IconSize(size))
                        }
                        ConfigKey::FileView(super::schema::FileViewKey::ListRowHeight) => {
                            Some(crate::browser::geometry::LayoutChange::ListRowHeight(size))
                        }
                        _ => None,
                    };
                    if let Some(change) = change {
                        browser.layout = browser.layout.apply(change);
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                let invalid = (setting.clone(), display_value(value), error.expected.to_owned());
                match config_key {
                    ConfigKey::FileView(super::schema::FileViewKey::View) => browser.view_invalid = Some(invalid),
                    ConfigKey::FileView(super::schema::FileViewKey::TypeToSearch) => {
                        browser.type_to_search_invalid = Some(invalid);
                    }
                    _ => warnings.push(ConfigWarning::InvalidValue {
                        setting,
                        value: display_value(value),
                        expected: error.expected.to_owned(),
                        fallback: fallback_for(*config_key, &error),
                    }),
                }
            }
        }
    }
}

fn apply_behavior(
    entries: &[(ConfigKey, String, Value)],
    behavior: &mut BehaviorLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => {
                if matches!(config_key, ConfigKey::Behavior(super::schema::BehaviorKey::SmoothScrolling)) {
                    behavior.smooth_scrolling = Some(enabled);
                }
            }
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    match config_key {
                        ConfigKey::Behavior(super::schema::BehaviorKey::DoubleClickMs) => {
                            behavior.double_click_ms = Some(size);
                        }
                        ConfigKey::Behavior(super::schema::BehaviorKey::DragThresholdCells) => {
                            behavior.drag_threshold_cells = Some(size);
                        }
                        ConfigKey::Behavior(super::schema::BehaviorKey::LoadingDelayMs) => {
                            behavior.loading_delay_ms = Some(size);
                        }
                        ConfigKey::Behavior(super::schema::BehaviorKey::WheelStep) => behavior.wheel_step = Some(size),
                        ConfigKey::Behavior(super::schema::BehaviorKey::SmoothScrollMs) => {
                            behavior.smooth_scroll_ms = Some(super::behavior::BehaviorSettings::clamp_smooth_ms(size));
                        }
                        _ => {}
                    }
                }
            }
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

fn apply_preview(
    entries: &[(ConfigKey, String, Value)],
    preview: &mut PreviewLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    preview.width = Some(size);
                }
            }
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Preview(super::schema::PreviewKey::Enabled) => preview.enabled = Some(enabled),
                ConfigKey::Preview(super::schema::PreviewKey::LineNumbers) => preview.line_numbers = Some(enabled),
                ConfigKey::Preview(super::schema::PreviewKey::InfoDetails) => preview.info_details = Some(enabled),
                ConfigKey::Preview(super::schema::PreviewKey::Divider) => preview.divider = Some(enabled),
                ConfigKey::Preview(super::schema::PreviewKey::FolderSummary) => preview.folder_summary = Some(enabled),
                ConfigKey::Preview(super::schema::PreviewKey::TreeConnectorColor) => {
                    preview.tree_connector_color = Some(enabled);
                }
                ConfigKey::Preview(super::schema::PreviewKey::FolderIcons) => preview.folder_icons = Some(enabled),
                _ => {}
            },
            Ok(SettingValue::Wrap(mode)) => preview.wrap = Some(mode),
            Ok(SettingValue::InfoMode(mode)) => preview.info = Some(mode),
            Ok(SettingValue::FolderStyle(style)) => preview.folder_style = Some(style),
            Ok(SettingValue::TreeStyle(style)) => preview.tree_style = Some(style),
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

fn apply_terminal(
    entries: &[(ConfigKey, String, Value)],
    terminal: &mut TerminalLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    match config_key {
                        ConfigKey::Terminal(super::schema::TerminalKey::Height) => terminal.height = Some(size),
                        ConfigKey::Terminal(super::schema::TerminalKey::ScrollbackMb) => {
                            terminal.scrollback_mb = Some(size);
                        }
                        _ => {}
                    }
                }
            }
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Terminal(super::schema::TerminalKey::InsideFileView) => {
                    terminal.inside_file_view = Some(enabled);
                }
                ConfigKey::Terminal(super::schema::TerminalKey::ThemeSync) => terminal.theme_sync = Some(enabled),
                ConfigKey::Terminal(super::schema::TerminalKey::KeepOpenOnExit) => {
                    terminal.keep_open_on_exit = Some(enabled);
                }
                ConfigKey::Terminal(super::schema::TerminalKey::PasteOnDrop) => terminal.paste_on_drop = Some(enabled),
                ConfigKey::Terminal(super::schema::TerminalKey::OpenAtHome) => terminal.open_at_home = Some(enabled),
                _ => {}
            },
            Ok(SettingValue::TerminalShell(text)) => terminal.shell = Some(text),
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

fn apply_status_bar(
    entries: &[(ConfigKey, String, Value)],
    status: &mut StatusBarLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::StatusBar(super::schema::StatusBarKey::Enabled) => status.enabled = Some(enabled),
                ConfigKey::StatusBar(super::schema::StatusBarKey::ShowSize) => status.show_size = Some(enabled),
                ConfigKey::StatusBar(super::schema::StatusBarKey::ShowHidden) => status.show_hidden = Some(enabled),
                ConfigKey::StatusBar(super::schema::StatusBarKey::ShowBreakdown) => {
                    status.show_breakdown = Some(enabled);
                }
                ConfigKey::StatusBar(super::schema::StatusBarKey::ShowSort) => status.show_sort = Some(enabled),
                ConfigKey::StatusBar(super::schema::StatusBarKey::ShowView) => status.show_view = Some(enabled),
                ConfigKey::StatusBar(super::schema::StatusBarKey::Transient) => status.transient = Some(enabled),
                ConfigKey::StatusBar(super::schema::StatusBarKey::TransientNavigation) => {
                    status.transient_navigation = Some(enabled);
                }
                _ => {}
            },
            Ok(SettingValue::Integer(number)) => {
                let Ok(size) = u16::try_from(number) else {
                    continue;
                };
                match config_key {
                    ConfigKey::StatusBar(super::schema::StatusBarKey::Padding) => status.padding = Some(size),
                    ConfigKey::StatusBar(super::schema::StatusBarKey::TransientMs) => status.transient_ms = Some(size),
                    _ => {}
                }
            }
            Ok(SettingValue::CountStyle(parsed)) => status.count = Some(parsed),
            Ok(SettingValue::StatusAlign(parsed)) => status.align = Some(parsed),
            Ok(SettingValue::StatusSurface(parsed)) => status.surface = Some(parsed),
            Ok(SettingValue::StatusSizeFormat(parsed)) => status.size_format = Some(parsed),
            Ok(SettingValue::StatusClick(parsed)) => status.click = Some(parsed),
            Ok(SettingValue::StatusPosition(parsed)) => status.position = Some(parsed),
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

fn apply_advanced(
    entries: &[(ConfigKey, String, Value)],
    advanced: &mut AdvancedLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => advanced.overlay = Some(enabled),
            Ok(SettingValue::OverlayCorner(corner)) => advanced.corner = Some(corner),
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::Advanced(super::schema::AdvancedKey::DebugOverlay) => advanced.overlay = Some(false),
                    ConfigKey::Advanced(super::schema::AdvancedKey::DebugOverlayCorner) => {
                        advanced.corner = Some(super::advanced::OverlayCorner::default());
                    }
                    _ => {}
                }
            }
        }
    }
}

fn apply_performance(
    entries: &[(ConfigKey, String, Value)],
    performance: &mut PerformanceLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Performance(super::schema::PerformanceKey::WindowedRendering) => {
                    performance.windowed_rendering = Some(enabled);
                }
                ConfigKey::Performance(super::schema::PerformanceKey::StreamedLoading) => {
                    performance.streamed_loading = Some(enabled);
                }
                ConfigKey::Performance(super::schema::PerformanceKey::Thumbnails) => {
                    performance.thumbnails = Some(enabled);
                }
                _ => {}
            },
            Ok(SettingValue::CacheMode(mode)) => match config_key {
                ConfigKey::Performance(super::schema::PerformanceKey::IconCache) => {
                    performance.icon_cache = Some(mode);
                }
                ConfigKey::Performance(super::schema::PerformanceKey::ArchiveIndexCache) => {
                    performance.archive_index_cache = Some(mode);
                }
                _ => performance.thumbnail_cache = Some(mode),
            },
            Ok(SettingValue::Integer(number)) => {
                if let Ok(value) = u16::try_from(number) {
                    performance.thumbnail_file_cap = Some(super::performance::PerformanceSettings::clamp_cap(value));
                }
            }
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::Performance(super::schema::PerformanceKey::WindowedRendering) => {
                        performance.windowed_rendering = Some(crate::config::WINDOWED_RENDERING_DEFAULT);
                    }
                    ConfigKey::Performance(super::schema::PerformanceKey::StreamedLoading) => {
                        performance.streamed_loading = Some(crate::config::STREAMED_LOADING_DEFAULT);
                    }
                    ConfigKey::Performance(super::schema::PerformanceKey::Thumbnails) => {
                        performance.thumbnails = Some(crate::config::THUMBNAILS_DEFAULT);
                    }
                    ConfigKey::Performance(super::schema::PerformanceKey::ThumbnailFileCap) => {
                        performance.thumbnail_file_cap = Some(crate::config::THUMBNAIL_FILE_CAP_DEFAULT_MIB);
                    }
                    ConfigKey::Performance(super::schema::PerformanceKey::ThumbnailCache) => {
                        performance.thumbnail_cache = Some(crate::config::THUMBNAIL_CACHE_DEFAULT);
                    }
                    ConfigKey::Performance(super::schema::PerformanceKey::IconCache) => {
                        performance.icon_cache = Some(crate::config::ICON_CACHE_DEFAULT);
                    }
                    ConfigKey::Performance(super::schema::PerformanceKey::ArchiveIndexCache) => {
                        performance.archive_index_cache = Some(crate::config::ARCHIVE_INDEX_CACHE_DEFAULT);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn apply_notification(
    entries: &[(ConfigKey, String, Value)],
    notification: &mut NotificationLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Notification(super::schema::NotificationKey::ShowIcons) => {
                    notification.show_icons = Some(enabled);
                }
                ConfigKey::Notification(super::schema::NotificationKey::Animation) => {
                    notification.animation = Some(enabled);
                }
                _ => {}
            },
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    notification.duration_ms = Some(super::notification::NotificationDuration::new(size).get());
                }
            }
            Ok(SettingValue::DesktopNoticePolicy(policy)) => notification.desktop = Some(policy),
            Ok(SettingValue::NotificationVerbosity(verbosity)) => notification.verbosity = Some(verbosity),
            Ok(SettingValue::ToastPosition(position)) => notification.position = Some(position),
            Ok(SettingValue::BarStyle(style)) => notification.bar_style = Some(style),
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::Notification(super::schema::NotificationKey::DurationMs) => {
                        notification.duration_ms = Some(crate::config::NOTIFICATION_DURATION_DEFAULT);
                    }
                    ConfigKey::Notification(super::schema::NotificationKey::Desktop) => {
                        notification.desktop = Some(crate::config::DESKTOP_NOTICE_DEFAULT);
                    }
                    ConfigKey::Notification(super::schema::NotificationKey::Verbosity) => {
                        notification.verbosity = Some(super::notification::NOTIFICATION_VERBOSITY_DEFAULT);
                    }
                    ConfigKey::Notification(super::schema::NotificationKey::Position) => {
                        notification.position = Some(super::notification::TOAST_POSITION_DEFAULT);
                    }
                    ConfigKey::Notification(super::schema::NotificationKey::BarStyle) => {
                        notification.bar_style = Some(super::notification::BAR_STYLE_DEFAULT);
                    }
                    ConfigKey::Notification(super::schema::NotificationKey::ShowIcons) => {
                        notification.show_icons = Some(super::notification::SHOW_ICONS_DEFAULT);
                    }
                    ConfigKey::Notification(super::schema::NotificationKey::Animation) => {
                        notification.animation = Some(crate::config::NOTIFICATION_ANIMATION_DEFAULT);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn apply_context_menu(
    entries: &[(ConfigKey, String, Value)],
    context: &mut ContextMenuLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        let ConfigKey::ContextMenu(key) = config_key else {
            continue;
        };
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => match key {
                super::schema::ContextMenuKey::Enabled => context.enabled = Some(enabled),
                super::schema::ContextMenuKey::ShowIcons => context.show_icons = Some(enabled),
                super::schema::ContextMenuKey::ShowShortcuts => context.show_shortcuts = Some(enabled),
                super::schema::ContextMenuKey::LabelCounts => context.label_counts = Some(enabled),
                super::schema::ContextMenuKey::ShowHeader => context.show_header = Some(enabled),
                super::schema::ContextMenuKey::ShowCustomizeRow => context.show_customize_row = Some(enabled),
                super::schema::ContextMenuKey::TypeAhead => context.type_ahead = Some(enabled),
                super::schema::ContextMenuKey::AnimateReorder => context.animate_reorder = Some(enabled),
                super::schema::ContextMenuKey::ReorderMs => {}
            },
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    context.reorder_ms = Some(size);
                }
            }
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

fn apply_keys(
    entries: &[(ConfigKey, String, Value)],
    preset: &mut Option<KeymapPreset>,
    overrides: &mut Vec<(Action, Vec<String>)>,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::KeymapPreset(parsed)) => *preset = Some(parsed),
            Ok(SettingValue::ShortcutList(parsed)) => {
                let ConfigKey::Binding(action) = config_key else {
                    warnings.push(ConfigWarning::UnknownSetting { setting });
                    continue;
                };
                overrides.push((*action, parsed));
            }
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, ConfigError, ConfigOrigin, load_with_environment};
    use crate::config::BrowserView;
    use crate::config::path::ConfigEnvironment;
    use crate::config::ui::UiStyle;
    use crate::config::warning::ConfigWarning;
    use crate::icons::{IconMode, IconStyle, IconTransparency};
    use crate::theme::{BUILT_INS, Color, ThemeMode, ThemeName, ThemeOverrides};
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_PATH: AtomicU64 = AtomicU64::new(0);

    struct TestPath {
        path: PathBuf,
        directory: bool,
    }

    impl TestPath {
        fn new(label: &str) -> Self {
            let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-config-{label}-{}-{sequence}", std::process::id()));
            Self { path, directory: false }
        }

        fn directory(mut self) -> Self {
            self.directory = true;
            self
        }

        fn write(&self, contents: &str) -> io::Result<()> {
            fs::write(&self.path, contents)
        }

        fn write_bytes(&self, contents: &[u8]) -> io::Result<()> {
            fs::write(&self.path, contents)
        }
    }

    impl Drop for TestPath {
        fn drop(&mut self) {
            if self.directory {
                let _ = fs::remove_dir(&self.path);
            } else {
                let _ = fs::remove_file(&self.path);
            }
        }
    }

    fn environment_for(path: &Path) -> ConfigEnvironment {
        ConfigEnvironment { xdg_config_home: None, home: None, tfm_config: Some(path.to_owned()) }
    }

    fn load_text(path: &TestPath, contents: &str) -> Result<super::LoadedConfig, ConfigError> {
        path.write(contents).expect("the config file should be written");
        load_with_environment(None, &environment_for(&path.path))
    }

    fn append_overrides(contents: &mut String, overrides: &ThemeOverrides) {
        for key in ThemeOverrides::keys() {
            let color = overrides.get(key).expect("the test override should be present");
            contents.push_str(key);
            contents.push_str(" = \"");
            contents.push_str(&color.to_hex());
            contents.push_str("\"\n");
        }
    }

    fn tokyonight_overrides() -> ThemeOverrides {
        let preset =
            BUILT_INS.iter().find(|preset| preset.slug == "tokyonight").expect("the Tokyo Night preset should exist");
        ThemeOverrides::from_resolved_theme(&preset.dark)
    }

    #[test]
    fn a_missing_default_file_uses_defaults() {
        let base = TestPath::new("missing-default");
        let environment = ConfigEnvironment { xdg_config_home: Some(base.path.clone()), home: None, tfm_config: None };
        let loaded = load_with_environment(None, &environment).expect("the missing default should be allowed");
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.location.origin, ConfigOrigin::Default);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn a_missing_command_line_file_is_an_error() {
        let path = TestPath::new("missing-command-line");
        let error = load_with_environment(Some(&path.path), &ConfigEnvironment::default())
            .expect_err("the missing command-line file should fail");
        assert!(matches!(error, ConfigError::Missing { origin: ConfigOrigin::CommandLine, .. }));
    }

    #[test]
    fn a_missing_environment_file_is_an_error() {
        let path = TestPath::new("missing-environment");
        let error = load_with_environment(None, &environment_for(&path.path))
            .expect_err("the missing environment file should fail");
        assert!(matches!(error, ConfigError::Missing { .. }));
        assert!(error.to_string().contains(&path.path.to_string_lossy().into_owned()));
    }

    #[test]
    fn a_directory_in_place_of_a_config_file_is_an_error() {
        let path = TestPath::new("directory").directory();
        fs::create_dir(&path.path).expect("the config directory should be created");
        let error = load_with_environment(None, &environment_for(&path.path)).expect_err("the directory should fail");
        assert!(matches!(error, ConfigError::NotRegularFile { .. }));
    }

    #[test]
    fn a_file_over_the_read_cap_is_rejected() {
        let path = TestPath::new("too-large");
        let cap = crate::sys::file::CONFIG_READ_MAX;
        path.write_bytes(&vec![b'#'; cap + 1]).expect("the oversized config should be written");

        let error =
            load_with_environment(None, &environment_for(&path.path)).expect_err("the oversized config should fail");

        assert!(matches!(error, ConfigError::TooLarge { ref cap, .. } if *cap == crate::sys::file::CONFIG_READ_MAX));
        assert!(error.to_string().contains(&cap.to_string()), "the message should name the cap");
    }

    #[test]
    fn valid_theme_values_load_independently() {
        let path = TestPath::new("valid");
        let loaded = load_text(&path, "[appearance]\nname = \"github\"\nmode = \"light\"\nbg = \"#102030\"\n")
            .expect("the valid config should load");
        assert_eq!(loaded.config.theme.name().as_str(), "github");
        assert_eq!(loaded.config.theme.mode(), ThemeMode::Light);
        assert_eq!(loaded.config.theme.overrides().get("bg"), Some(Color::from_rgb(0x10, 0x20, 0x30)));
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn missing_theme_values_use_the_documented_defaults() {
        let path = TestPath::new("missing-theme-values");
        let loaded = load_text(&path, "[appearance]\naccent = \"#abcdef\"\n").expect("the partial theme should load");
        assert_eq!(loaded.config.theme.name().as_str(), "tokyonight");
        assert_eq!(loaded.config.theme.mode(), ThemeMode::Dark);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn system_theme_values_are_valid() {
        let path = TestPath::new("system-theme");
        let loaded = load_text(&path, "[appearance]\nname = \"system\"\nmode = \"system\"\n")
            .expect("the system theme should load");
        assert!(loaded.config.theme.name().is_system());
        assert_eq!(loaded.config.theme.mode(), ThemeMode::System);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn notification_settings_load_and_the_legacy_duration_moves() {
        let path = TestPath::new("notifications");
        let loaded = load_text(
            &path,
            "[notifications]\nduration-ms = 1200\ndesktop = \"always\"\nanimation = false\nverbosity = \"errors\"\nposition = \"bottom-left\"\nbar-style = \"pipes\"\nshow-icons = true\n",
        )
        .expect("the notification settings should load");
        assert_eq!(loaded.config.notifications.duration().get(), 1200);
        assert_eq!(loaded.config.notifications.desktop(), crate::config::DesktopNoticePolicy::Always);
        assert!(!loaded.config.notifications.animation());
        assert_eq!(loaded.config.notifications.verbosity(), crate::config::notification::NotificationVerbosity::Errors);
        assert_eq!(loaded.config.notifications.position(), crate::config::notification::ToastPosition::BottomLeft);
        assert_eq!(loaded.config.notifications.bar_style(), crate::config::notification::BarStyle::Pipes);
        assert!(loaded.config.notifications.show_icons());
        assert_eq!(loaded.warnings, Vec::new());

        let legacy = TestPath::new("notifications-legacy");
        let loaded = load_text(&legacy, "[ui]\ntoast-duration-ms = 1400\n").expect("the legacy duration should load");
        assert_eq!(loaded.config.notifications.duration().get(), 1400);
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].to_string().contains("notifications.duration-ms"));
    }

    #[test]
    fn an_invalid_notification_value_falls_back_with_an_exact_warning() {
        let path = TestPath::new("notifications-invalid");
        let loaded =
            load_text(&path, "[notifications]\ndesktop = \"sometimes\"\nduration-ms = 999\nposition = \"middle\"\n")
                .expect("an invalid notification value falls back");
        assert_eq!(loaded.config.notifications.desktop(), crate::config::DesktopNoticePolicy::Auto);
        assert_eq!(loaded.config.notifications.position(), crate::config::notification::ToastPosition::TopRight);
        assert_eq!(
            loaded.config.notifications.duration().get(),
            3000,
            "the invalid duration falls back to the default"
        );
        assert_eq!(loaded.warnings.len(), 3);
    }

    #[test]
    fn the_ui_style_loads_independently() {
        let path = TestPath::new("ui-style");
        let loaded = load_text(&path, "[appearance]\nui-style = \"outline\"\n").expect("the UI style should load");

        assert_eq!(loaded.config.ui.style(), UiStyle::Outline);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn an_invalid_ui_style_falls_back_to_solid_with_an_exact_warning() {
        let path = TestPath::new("invalid-ui-style");
        let loaded =
            load_text(&path, "[appearance]\nui-style = \"outline-partial\"\n").expect("the UI style should fall back");

        assert_eq!(loaded.config.ui.style(), UiStyle::Solid);
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'appearance.ui-style' = 'outline-partial' isn't valid; expected one of solid, outline. Using 'solid'."
        );
    }

    #[test]
    fn the_transparent_bg_loads_independently() {
        let path = TestPath::new("transparent-bg");
        let loaded =
            load_text(&path, "[appearance]\ntransparent-bg = \"force\"\n").expect("the background mode should load");

        assert_eq!(loaded.config.ui.transparent_bg(), crate::config::TransparentBg::Force);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn legacy_transparent_bg_values_migrate_silently() {
        for (text, expected) in [
            ("\"opaque\"", crate::config::TransparentBg::Off),
            ("false", crate::config::TransparentBg::Off),
            ("\"on\"", crate::config::TransparentBg::Force),
            ("\"transparent\"", crate::config::TransparentBg::Force),
            ("true", crate::config::TransparentBg::Force),
        ] {
            let path = TestPath::new("transparent-bg-legacy");
            let contents = format!("[appearance]\ntransparent-bg = {text}\n");
            let loaded = load_text(&path, &contents).expect("the legacy value should migrate");
            assert_eq!(loaded.config.ui.transparent_bg(), expected, "{text} should migrate");
            assert_eq!(loaded.warnings, Vec::new(), "{text} migrates silently");
        }
    }

    #[test]
    fn an_invalid_transparent_bg_falls_back_to_off_with_an_exact_warning() {
        let path = TestPath::new("invalid-transparent-bg");
        let loaded = load_text(&path, "[appearance]\ntransparent-bg = \"yes\"\n").expect("the mode should fall back");

        assert_eq!(loaded.config.ui.transparent_bg(), crate::config::TransparentBg::Off);
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'appearance.transparent-bg' = 'yes' isn't valid; expected one of off, force. Using 'off'."
        );
    }

    #[test]
    fn the_legacy_ui_transparent_bg_loads_with_a_moved_warning() {
        let path = TestPath::new("transparent-bg-legacy-section");
        let loaded = load_text(&path, "[ui]\ntransparent-bg = \"on\"\n").expect("the legacy section should load");

        assert_eq!(loaded.config.ui.transparent_bg(), crate::config::TransparentBg::Force);
        assert_eq!(
            loaded.warnings,
            vec![ConfigWarning::MovedSetting {
                from: "ui.transparent-bg".to_owned(),
                to: "appearance.transparent-bg".to_owned(),
            }]
        );
    }

    #[test]
    fn icon_settings_load_independently() {
        let path = TestPath::new("icon-settings");
        let loaded = load_text(
            &path,
            "[appearance]\nicon-style = \"outline\"\nicon-transparency = \"alpha-except-floating\"\nicon-mode = \"glyph\"\n",
        )
        .expect("the icon settings should load");

        assert_eq!(loaded.config.icons.style(), IconStyle::Outline);
        assert_eq!(loaded.config.icons.transparency(), IconTransparency::AlphaExceptFloating);
        assert_eq!(loaded.config.icons.mode(), IconMode::Glyph);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn the_icon_mode_defaults_to_raster() {
        let path = TestPath::new("icon-mode-default");
        let loaded = load_text(&path, "").expect("the default config should load");

        assert_eq!(loaded.config.icons.mode(), IconMode::Raster);
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn legacy_forced_glyphs_values_migrate_with_a_moved_warning() {
        for (text, expected) in [("true", IconMode::Glyph), ("false", IconMode::Raster)] {
            let path = TestPath::new("forced-glyphs-legacy");
            let contents = format!("[appearance]\nforced-glyphs = {text}\n");
            let loaded = load_text(&path, &contents).expect("the legacy value should migrate");
            assert_eq!(loaded.config.icons.mode(), expected, "{text} should migrate");
            assert_eq!(
                loaded.warnings,
                vec![ConfigWarning::MovedSetting {
                    from: "appearance.forced-glyphs".to_owned(),
                    to: "appearance.icon-mode".to_owned(),
                }],
                "{text} keeps the moved-key warning only"
            );
        }
    }

    #[test]
    fn thumbnail_fit_moves_from_appearance_and_ui_with_a_warning() {
        for section in ["appearance", "ui"] {
            let path = TestPath::new("thumbnail-fit-moved");
            let contents = format!("[{section}]\nthumbnail-fit = \"crop\"\n");
            let loaded = load_text(&path, &contents).expect("the moved key should load");

            assert_eq!(
                loaded.config.browser.thumbnail_fit(),
                crate::config::ThumbnailFit::Crop,
                "{section} keeps the value"
            );
            assert_eq!(
                loaded.warnings,
                vec![ConfigWarning::MovedSetting {
                    from: format!("{section}.thumbnail-fit"),
                    to: "file-view.thumbnail-fit".to_owned(),
                }],
                "{section} reports one moved-key warning"
            );
        }
    }

    #[test]
    fn the_scrim_settings_load_from_appearance_and_legacy_ui() {
        let path = TestPath::new("scrim-settings");
        let loaded = load_text(&path, "[appearance]\nscrim-style = \"dim\"\nscrim-strength = 50\n")
            .expect("the scrim settings should load");
        assert_eq!(loaded.config.ui.scrim().style(), crate::config::ScrimStyle::Dim);
        assert_eq!(loaded.config.ui.scrim().strength(), 50);
        assert_eq!(loaded.warnings, Vec::new(), "the current section needs no warning");

        let path = TestPath::new("scrim-legacy");
        let loaded =
            load_text(&path, "[ui]\nscrim = \"none\"\nscrim-dim = 70\n").expect("the legacy scrim keys should load");
        assert_eq!(loaded.config.ui.scrim().style(), crate::config::ScrimStyle::None);
        assert_eq!(loaded.config.ui.scrim().strength(), 70);
        assert_eq!(loaded.warnings.len(), 2, "both moved keys warn once");

        let path = TestPath::new("scrim-invalid");
        let loaded = load_text(&path, "[appearance]\nscrim-style = \"blur\"\nscrim-strength = 99\n")
            .expect("invalid scrim values fall back");
        assert_eq!(loaded.config.ui.scrim(), crate::config::ScrimSettings::default());
        assert_eq!(loaded.warnings.len(), 2, "each invalid value warns");
    }

    #[test]
    fn a_stale_forced_glyphs_warns_and_loses_to_icon_mode() {
        let path = TestPath::new("forced-glyphs-stale");
        let loaded = load_text(&path, "[appearance]\nforced-glyphs = true\nicon-mode = \"blocks\"\n")
            .expect("the canonical mode should win");

        assert_eq!(loaded.config.icons.mode(), IconMode::Blocks);
        assert_eq!(
            loaded.warnings,
            vec![ConfigWarning::MovedSetting {
                from: "appearance.forced-glyphs".to_owned(),
                to: "appearance.icon-mode".to_owned(),
            }]
        );
    }

    #[test]
    fn an_invalid_icon_mode_falls_back_to_raster_with_an_exact_warning() {
        let path = TestPath::new("invalid-icon-mode");
        let loaded = load_text(&path, "[appearance]\nicon-mode = \"neon\"\n").expect("the mode should fall back");

        assert_eq!(loaded.config.icons.mode(), IconMode::Raster);
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'appearance.icon-mode' = 'neon' isn't valid; expected one of raster, blocks, glyph. Using 'raster'."
        );
    }

    #[test]
    fn invalid_icon_settings_use_their_documented_fallbacks() {
        let path = TestPath::new("invalid-icon-settings");
        let loaded = load_text(
            &path,
            "[appearance]\nicon-style = \"thin\"\nicon-transparency = \"glass\"\nicon-mode = \"neon\"\n",
        )
        .expect("the icon settings should fall back");

        assert_eq!(loaded.config.icons.style(), IconStyle::Filled);
        assert_eq!(loaded.config.icons.transparency(), IconTransparency::Flatten);
        assert_eq!(loaded.config.icons.mode(), IconMode::Raster);
        assert_eq!(loaded.warnings.len(), 3);
    }

    #[test]
    fn unknown_ui_keys_keep_their_exact_paths() {
        let path = TestPath::new("unknown-ui-style");
        let loaded = load_text(&path, "[appearance]\nui-style = \"solid\"\nnotAKey = true\n")
            .expect("the UI section should load");

        assert_eq!(loaded.config.ui.style(), UiStyle::Solid);
        assert_eq!(loaded.warnings, vec![ConfigWarning::UnknownSetting { setting: "appearance.notAKey".to_owned() }]);
    }

    #[test]
    fn the_removed_show_only_this_warns_once_and_still_loads() {
        let path = TestPath::new("show-only-this");
        let loaded = load_text(&path, "[context-menu]\nshow-only-this = true\nenabled = false\n")
            .expect("the removed key should not stop the document");

        assert!(!loaded.config.context_menu.enabled(), "the remaining keys still apply");
        assert_eq!(
            loaded.warnings,
            vec![ConfigWarning::InvalidValue {
                setting: "context-menu.show-only-this".to_owned(),
                value: "true".to_owned(),
                expected: "a removed setting".to_owned(),
                fallback: "ignored".to_owned(),
            }]
        );
        assert!(
            !loaded.warnings.iter().any(|warning| matches!(
                warning,
                ConfigWarning::UnknownSetting { setting } if setting == "context-menu.show-only-this"
            )),
            "the removed key is not also reported as unknown"
        );
    }

    #[test]
    fn invalid_values_fall_back_without_discarding_valid_values() {
        let path = TestPath::new("fallbacks");
        let loaded = load_text(
            &path,
            "[appearance]\nname = \"not-a-theme\"\nmode = \"blue\"\nbg = \"not-a-color\"\naccent = \"#abcdef\"\n",
        )
        .expect("the config should load with warnings");
        assert_eq!(loaded.config.theme.name().as_str(), "tokyonight");
        assert_eq!(loaded.config.theme.mode(), ThemeMode::Dark);
        assert_eq!(loaded.config.theme.overrides().get("bg"), None);
        assert_eq!(loaded.config.theme.overrides().get("accent"), Some(Color::from_rgb(0xab, 0xcd, 0xef)));
        assert_eq!(loaded.warnings.len(), 3);
        let messages: Vec<_> = loaded.warnings.iter().map(ToString::to_string).collect();
        assert!(messages.iter().any(|message| {
            message.contains("'appearance.name' = 'not-a-theme' isn't valid") && message.contains("Using 'tokyonight'")
        }));
        assert!(messages.iter().any(|message| {
            message.contains("'appearance.mode' = 'blue' isn't valid") && message.contains("Using 'dark'")
        }));
        assert!(messages.iter().any(|message| {
            message.contains("'appearance.bg' = 'not-a-color' isn't valid")
                && message.contains("Using the selected preset value")
        }));
    }

    #[test]
    fn every_flat_override_loads_from_the_theme_section() {
        let path = TestPath::new("all-overrides");
        let mut contents = String::from("[appearance]\n");
        for key in ThemeOverrides::keys() {
            contents.push_str(key);
            contents.push_str(" = \"#010203\"\n");
        }
        let loaded = load_text(&path, &contents).expect("every override should load");
        for key in ThemeOverrides::keys() {
            assert_eq!(
                loaded.config.theme.overrides().get(key),
                Some(Color::from_rgb(0x01, 0x02, 0x03)),
                "{key} should load"
            );
        }
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn a_materialized_builtin_palette_does_not_mask_the_selected_preset() {
        let path = TestPath::new("materialized-preset");
        let mut contents = String::from("[appearance]\nname = \"aura\"\nmode = \"dark\"\n");
        append_overrides(&mut contents, &tokyonight_overrides());

        let loaded = load_text(&path, &contents).expect("the legacy config should load");

        assert_eq!(loaded.config.theme.name().as_str(), "aura");
        assert_eq!(loaded.config.theme.mode(), ThemeMode::Dark);
        assert!(
            ThemeOverrides::keys().all(|key| loaded.config.theme.overrides().get(key).is_none()),
            "the materialized palette should not override the selected preset"
        );
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn a_materialized_light_palette_infers_its_preset_and_mode() {
        let path = TestPath::new("materialized-light-preset");
        let preset =
            BUILT_INS.iter().find(|preset| preset.slug == "tokyonight").expect("the Tokyo Night preset should exist");
        let light = &preset.light;
        let mut contents = String::from("[appearance]\n");
        append_overrides(&mut contents, &ThemeOverrides::from_resolved_theme(light));

        let loaded = load_text(&path, &contents).expect("the legacy config should load");

        assert_eq!(loaded.config.theme.name().as_str(), "tokyonight");
        assert_eq!(loaded.config.theme.mode(), ThemeMode::Light);
        assert!(
            ThemeOverrides::keys().all(|key| loaded.config.theme.overrides().get(key).is_none()),
            "the materialized light palette should not remain an override"
        );
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn a_partial_builtin_palette_remains_a_custom_override() {
        let path = TestPath::new("partial-preset");
        let preset =
            BUILT_INS.iter().find(|preset| preset.slug == "tokyonight").expect("the Tokyo Night preset should exist");
        let mut contents = String::from("[appearance]\nname = \"aura\"\n");
        contents.push_str("bg = \"");
        contents.push_str(&preset.dark.surface_base.to_hex());
        contents.push_str("\"\n");

        let loaded = load_text(&path, &contents).expect("the partial config should load");

        assert_eq!(loaded.config.theme.name().as_str(), "aura");
        assert_eq!(loaded.config.theme.overrides().get("bg"), Some(preset.dark.surface_base));
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn a_complete_custom_palette_remains_a_custom_override() {
        let path = TestPath::new("custom-palette");
        let mut overrides = tokyonight_overrides();
        overrides.set("bg", Color::from_rgb(0x01, 0x02, 0x03)).expect("the background override should be known");
        let mut contents = String::from("[appearance]\nname = \"aura\"\n");
        append_overrides(&mut contents, &overrides);

        let loaded = load_text(&path, &contents).expect("the custom config should load");

        assert_eq!(loaded.config.theme.name().as_str(), "aura");
        assert_eq!(loaded.config.theme.overrides().get("bg"), Some(Color::from_rgb(0x01, 0x02, 0x03)));
        assert!(
            ThemeOverrides::keys().filter(|key| *key != "bg").all(|key| loaded
                .config
                .theme
                .overrides()
                .get(key)
                .is_some()),
            "the complete custom palette should remain intact"
        );
        assert_eq!(loaded.warnings, Vec::new());
    }

    #[test]
    fn duplicate_keys_across_sections_prefer_the_surface_section() {
        let path = TestPath::new("duplicate");
        let loaded = load_text(&path, "[browser]\ntile-gap = 2\n[file-view]\ntile-gap = 4\n")
            .expect("the mixed config should load");
        assert_eq!(loaded.config.browser.layout().gap(), 4, "the surface section wins");
        assert!(loaded.warnings.is_empty(), "a losing legacy duplicate is silent: {:?}", loaded.warnings);
    }

    #[test]
    fn legacy_invalid_values_name_the_as_written_path() {
        let path = TestPath::new("legacy-invalid");
        let loaded = load_text(&path, "[theme]\nname = \"bad\"\n").expect("the config should load");
        assert_eq!(
            loaded.warnings,
            vec![
                ConfigWarning::MovedSetting { from: "theme.name".to_owned(), to: "appearance.name".to_owned() },
                ConfigWarning::InvalidValue {
                    setting: "theme.name".to_owned(),
                    value: "'bad'".to_owned(),
                    expected: "a built-in theme name or 'system'".to_owned(),
                    fallback: "'tokyonight'".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn a_materialized_builtin_palette_loads_from_legacy_theme() {
        let path = TestPath::new("legacy-materialized");
        let mut contents = String::from("[theme]\n");
        append_overrides(&mut contents, &tokyonight_overrides());
        let loaded = load_text(&path, &contents).expect("the legacy palette should load");
        assert_eq!(loaded.config.theme.name().as_str(), "tokyonight");
        assert_eq!(loaded.config.theme.mode(), ThemeMode::Dark);
        assert!(ThemeOverrides::keys().all(|key| loaded.config.theme.overrides().get(key).is_none()));
    }

    #[test]
    fn legacy_sections_load_with_moved_warnings() {
        let path = TestPath::new("legacy");
        let loaded = load_text(
            &path,
            "[theme]\nname = \"aura\"\n[ui]\nui-style = \"outline\"\nsidebar-width = 32\n[browser]\ntile-gap = 2\ndouble-click-ms = 150\n",
        )
        .expect("legacy sections should load");
        assert_eq!(loaded.config.theme.name().as_str(), "aura");
        assert_eq!(loaded.config.ui.style(), UiStyle::Outline);
        assert_eq!(loaded.config.sidebar.width(), 32);
        assert_eq!(loaded.config.browser.layout().gap(), 2);
        assert_eq!(loaded.config.behavior.double_click_ms(), 150);
        let moved: Vec<_> = loaded
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                ConfigWarning::MovedSetting { from, to } => Some((from.as_str(), to.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            moved,
            vec![
                ("browser.double-click-ms", "behavior.double-click-ms"),
                ("browser.tile-gap", "file-view.tile-gap"),
                ("theme.name", "appearance.name"),
                ("ui.sidebar-width", "sidebar.sidebar-width"),
                ("ui.ui-style", "appearance.ui-style"),
            ]
        );
    }

    #[test]
    fn status_bar_settings_load_independently_with_fallbacks() {
        let path = TestPath::new("status-bar");
        let loaded = load_text(
            &path,
            "[status-bar]\nenabled = false\npadding = 4\ncount = \"selected\"\nposition = \"top\"\nclick-action = \"clear-selection\"\ntransient-ms = 1000\n",
        )
        .expect("the status config should load");
        assert!(!loaded.config.status_bar.enabled());
        assert_eq!(loaded.config.status_bar.padding(), 4);
        assert_eq!(loaded.config.status_bar.count(), crate::config::CountStyle::Selected);
        assert_eq!(loaded.config.status_bar.position(), crate::config::BarPosition::Top);
        assert_eq!(loaded.config.status_bar.click(), crate::config::StatusClick::ClearSelection);
        assert_eq!(loaded.config.status_bar.transient_ms(), 1000);
        assert_eq!(loaded.warnings, Vec::new());

        let path = TestPath::new("invalid-status-bar");
        let loaded = load_text(&path, "[status-bar]\nalign = \"middle\"\npadding = 9\n")
            .expect("the status config should fall back");
        assert_eq!(loaded.config.status_bar.align(), crate::config::Alignment::Right);
        assert_eq!(loaded.config.status_bar.padding(), crate::config::STATUS_PADDING_DEFAULT);
        assert_eq!(loaded.warnings.len(), 2);
    }

    #[test]
    fn advanced_settings_load_with_an_invalid_corner_fallback() {
        let path = TestPath::new("advanced");
        let loaded = load_text(&path, "[advanced]\ndebug-overlay = true\ndebug-overlay-corner = \"bottom-left\"\n")
            .expect("the advanced config should load");
        assert!(loaded.config.advanced.enabled());
        assert_eq!(loaded.config.advanced.corner(), crate::config::OverlayCorner::BottomLeft);
        assert_eq!(loaded.warnings, Vec::new());

        let path = TestPath::new("invalid-advanced");
        let loaded = load_text(&path, "[advanced]\ndebug-overlay = true\ndebug-overlay-corner = \"middle\"\n")
            .expect("the advanced config should fall back");
        assert!(loaded.config.advanced.enabled());
        assert_eq!(loaded.config.advanced.corner(), crate::config::OverlayCorner::TopRight);
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'advanced.debug-overlay-corner' = 'middle' isn't valid; expected one of top-left, top-right, bottom-left, bottom-right. Using 'top-right'."
        );
        assert!(!matches!(loaded.warnings[0], ConfigWarning::UnsupportedSection { .. }));
    }

    #[test]
    fn performance_settings_fall_back_to_on_for_an_invalid_value() {
        let path = TestPath::new("performance");
        let loaded = load_text(
            &path,
            "[performance]\nwindowed-rendering = false\nstreamed-loading = false\n[behavior]\nsmooth-scrolling = false\nsmooth-scroll-ms = 240\n",
        )
        .expect("the performance config should load");
        assert!(!loaded.config.performance.windowed_rendering());
        assert!(!loaded.config.performance.streamed_loading());
        assert!(!loaded.config.behavior.smooth_scrolling());
        assert_eq!(loaded.config.behavior.smooth_scroll_ms(), 240);
        assert_eq!(loaded.warnings, Vec::new());

        let path = TestPath::new("invalid-smooth");
        let loaded = load_text(&path, "[behavior]\nsmooth-scrolling = \"yes\"\nsmooth-scroll-ms = 900\n")
            .expect("the smooth config should fall back");
        assert!(!loaded.config.behavior.smooth_scrolling());
        assert_eq!(loaded.config.behavior.smooth_scroll_ms(), crate::config::SMOOTH_SCROLL_MS_DEFAULT);
        assert_eq!(loaded.warnings.len(), 2);

        let path = TestPath::new("invalid-performance");
        let loaded = load_text(&path, "[performance]\nwindowed-rendering = \"yes\"\n")
            .expect("the performance config should fall back");
        assert!(loaded.config.performance.windowed_rendering());
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'performance.windowed-rendering' = 'yes' isn't valid; expected true or false. Using true."
        );
        assert!(!matches!(loaded.warnings[0], ConfigWarning::UnsupportedSection { .. }));

        let path = TestPath::new("invalid-streamed-loading");
        let loaded = load_text(&path, "[performance]\nstreamed-loading = \"yes\"\n")
            .expect("the streamed-loading config should fall back");
        assert!(loaded.config.performance.streamed_loading());
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'performance.streamed-loading' = 'yes' isn't valid; expected true or false. Using true."
        );
    }

    #[test]
    fn thumbnail_cache_modes_load_and_fall_back() {
        let path = TestPath::new("thumbnail-cache");
        let loaded =
            load_text(&path, "[performance]\nthumbnail-cache = \"memory\"\n").expect("the cache mode should load");
        assert_eq!(loaded.config.performance.thumbnail_cache(), crate::thumbs::CacheMode::Memory);
        assert_eq!(loaded.warnings, Vec::new());

        let path = TestPath::new("invalid-thumbnail-cache");
        let loaded = load_text(&path, "[performance]\nthumbnail-cache = \"sometimes\"\n")
            .expect("the cache mode should fall back");
        assert_eq!(loaded.config.performance.thumbnail_cache(), crate::thumbs::CacheMode::Disk);
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'performance.thumbnail-cache' = 'sometimes' isn't valid; expected one of off, memory, disk. Using 'disk'."
        );
    }

    #[test]
    fn icon_cache_modes_load_and_fall_back() {
        let path = TestPath::new("icon-cache");
        let loaded = load_text(&path, "[performance]\nicon-cache = \"memory\"\n").expect("the mode should load");
        assert_eq!(loaded.config.performance.icon_cache(), crate::thumbs::CacheMode::Memory);
        assert_eq!(loaded.warnings, Vec::new());

        let path = TestPath::new("invalid-icon-cache");
        let loaded =
            load_text(&path, "[performance]\nicon-cache = \"sometimes\"\n").expect("the mode should fall back");
        assert_eq!(loaded.config.performance.icon_cache(), crate::thumbs::CacheMode::Disk);
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'performance.icon-cache' = 'sometimes' isn't valid; expected one of off, memory, disk. Using 'disk'."
        );
    }

    #[test]
    fn unknown_theme_and_browser_keys_have_exact_paths() {
        let path = TestPath::new("unknown");
        let loaded = load_text(&path, "[appearance]\nnotAKey = true\n[file-view]\nanything = true\n")
            .expect("the config should load with warnings");
        assert_eq!(
            loaded.warnings,
            vec![
                ConfigWarning::UnknownSetting { setting: "appearance.notAKey".to_owned() },
                ConfigWarning::UnknownSetting { setting: "file-view.anything".to_owned() },
            ]
        );
    }

    #[test]
    fn supported_browser_keys_load_without_warnings() {
        let path = TestPath::new("browser-config");
        let loaded = load_text(
            &path,
            "[file-view]\nview = \"list\"\nshow-hidden = true\nsort = \"size\"\nsort-direction = \"descending\"\nzoom = 2\nwrap = \"word\"\ntile-width = 20\ntile-height = 6\nicon-size = 3\nlist-row-height = 2\ntruncate-position = \"left\"\n[behavior]\ndouble-click-ms = 100\nloading-delay-ms = 50\n[sidebar]\nsidebar-width = 32\n",
        )
        .expect("the browser config should load");
        assert_eq!(loaded.warnings, Vec::new());
        assert_eq!(loaded.config.browser.view(), BrowserView::List);
        assert!(loaded.config.browser.show_hidden());
        assert_eq!(loaded.config.browser.sort(), crate::browser::SortMode::Size);
        assert_eq!(loaded.config.browser.direction(), crate::browser::SortDirection::Descending);
        assert_eq!(loaded.config.browser.zoom(), 2);
        assert_eq!(loaded.config.behavior.double_click_ms(), 100);
        assert_eq!(loaded.config.behavior.loading_delay_ms(), 50);
        assert_eq!(loaded.config.sidebar.width(), 32);
        let layout = loaded.config.browser.layout();
        assert_eq!(layout.wrap(), crate::browser::geometry::WrapMode::Word);
        assert_eq!(layout.tile_width(), 20);
        assert_eq!(layout.tile_height(), 6);
        assert_eq!(layout.icon_size(), 3);
        assert_eq!(layout.list_row_height(), 2);
        assert_eq!(layout.truncate(), crate::browser::geometry::TruncatePosition::Left);
    }

    #[test]
    fn the_folder_icon_toggles_load_per_surface() {
        let path = TestPath::new("folder-icons");
        let loaded = load_text(&path, "[file-view]\nfolder-icons = false\n[sidebar]\nfolder-icons = false\n")
            .expect("the toggles should load");
        assert_eq!(loaded.warnings, Vec::new());
        assert!(!loaded.config.browser.folder_icons());
        assert!(!loaded.config.sidebar.folder_icons());

        let path = TestPath::new("folder-icons-default");
        let loaded = load_text(&path, "").expect("the defaults should load");
        assert!(loaded.config.browser.folder_icons(), "the file view defaults on");
        assert!(loaded.config.sidebar.folder_icons(), "the sidebar defaults on");
    }

    #[test]
    fn invalid_folder_icon_toggles_fall_back_on() {
        let path = TestPath::new("folder-icons-invalid");
        let loaded = load_text(&path, "[file-view]\nfolder-icons = \"no\"\n[sidebar]\nfolder-icons = 1\n")
            .expect("the invalid toggles should fall back");
        assert_eq!(loaded.warnings.len(), 2);
        assert!(loaded.config.browser.folder_icons());
        assert!(loaded.config.sidebar.folder_icons());
    }

    #[test]
    fn sidebar_section_flags_load_independently() {
        let path = TestPath::new("sidebar-flags");
        let loaded = load_text(
            &path,
            "[sidebar]\nsidebar-width = 30\nsection-titles = true\nshow-user-dirs = false\nshow-bookmarks = false\nshow-devices = true\n",
        )
        .expect("the sidebar config should load");
        assert_eq!(loaded.warnings, Vec::new());
        assert_eq!(loaded.config.sidebar.width(), 30);
        assert!(loaded.config.sidebar.section_titles());
        let visibility = loaded.config.sidebar.visibility();
        assert!(!visibility.user_dirs());
        assert!(!visibility.bookmarks());
        assert!(visibility.devices());
    }

    #[test]
    fn the_title_position_loads_and_falls_back_to_left() {
        let path = TestPath::new("title-position");
        let loaded = load_text(&path, "[sidebar]\nsection-titles = true\nsection-title-position = \"right\"\n")
            .expect("the position should load");
        assert_eq!(loaded.warnings, Vec::new());
        assert_eq!(loaded.config.sidebar.title_position(), crate::config::TitlePosition::Right);

        let path = TestPath::new("title-position-invalid");
        let loaded = load_text(&path, "[sidebar]\nsection-title-position = \"center\"\n")
            .expect("the invalid position should fall back");
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(loaded.config.sidebar.title_position(), crate::config::TitlePosition::Left);
    }

    #[test]
    fn the_sidebar_title_loads_migrates_and_falls_back() {
        let path = TestPath::new("title-default");
        let loaded = load_text(&path, "").expect("the default title should load");
        assert_eq!(loaded.config.sidebar.title(), crate::config::SidebarTitle::Tfm);

        let path = TestPath::new("title-files");
        let loaded = load_text(&path, "[sidebar]\ntitle = \"files\"\n").expect("the title should load");
        assert_eq!(loaded.warnings, Vec::new());
        assert_eq!(loaded.config.sidebar.title(), crate::config::SidebarTitle::Files);

        let path = TestPath::new("title-legacy-visible");
        let loaded = load_text(&path, "[ui]\nsidebar-title = true\n").expect("the legacy boolean should migrate");
        assert_eq!(loaded.config.sidebar.title(), crate::config::SidebarTitle::Tfm);

        let path = TestPath::new("title-legacy-hidden");
        let loaded = load_text(&path, "[ui]\nsidebar-title = false\n").expect("the legacy boolean should migrate");
        assert_eq!(loaded.config.sidebar.title(), crate::config::SidebarTitle::None);
        assert!(loaded.warnings.iter().any(|warning| matches!(
            warning,
            ConfigWarning::MovedSetting { from, .. } if from.as_str() == "ui.sidebar-title"
        )));

        let path = TestPath::new("title-invalid");
        let loaded = load_text(&path, "[sidebar]\ntitle = \"Files\"\n").expect("the invalid title should fall back");
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(loaded.config.sidebar.title(), crate::config::SidebarTitle::Tfm);
    }

    #[test]
    fn invalid_sidebar_flags_fall_back_to_their_defaults() {
        let path = TestPath::new("sidebar-invalid");
        let loaded =
            load_text(&path, "[sidebar]\nsection-titles = \"yes\"\nshow-user-dirs = 1\nshow-bookmarks = false\n")
                .expect("the sidebar config should fall back");
        assert_eq!(loaded.warnings.len(), 2);
        assert!(!loaded.config.sidebar.section_titles());
        assert!(loaded.config.sidebar.visibility().user_dirs());
        assert!(!loaded.config.sidebar.visibility().bookmarks());
    }

    #[test]
    fn legacy_sidebar_flags_load_with_renamed_moved_warnings() {
        let path = TestPath::new("sidebar-legacy");
        let loaded = load_text(
            &path,
            "[ui]\nsidebar-section-titles = true\nsidebar-show-user-dirs = false\nsidebar-show-bookmarks = false\nsidebar-show-devices = false\n",
        )
        .expect("the legacy sidebar flags should load");
        assert!(loaded.config.sidebar.section_titles());
        let visibility = loaded.config.sidebar.visibility();
        assert!(!visibility.user_dirs());
        assert!(!visibility.bookmarks());
        assert!(!visibility.devices());
        let moved: Vec<_> = loaded
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                ConfigWarning::MovedSetting { from, to } => Some((from.as_str(), to.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            moved,
            vec![
                ("ui.sidebar-section-titles", "sidebar.section-titles"),
                ("ui.sidebar-show-bookmarks", "sidebar.show-bookmarks"),
                ("ui.sidebar-show-devices", "sidebar.show-devices"),
                ("ui.sidebar-show-user-dirs", "sidebar.show-user-dirs"),
            ]
        );
    }

    #[test]
    fn legacy_ui_search_flags_move_and_the_yazi_preset_disables_type_to_search() {
        let path = TestPath::new("search-legacy");
        let loaded = load_text(&path, "[ui]\ntype-to-search = false\nrecursive-search = true\n")
            .expect("the legacy search flags should load");
        assert!(!loaded.config.browser.type_to_search());
        assert!(loaded.config.browser.recursive_search());
        let moved: Vec<_> = loaded
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                ConfigWarning::MovedSetting { from, to } => Some((from.as_str(), to.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            moved,
            vec![
                ("ui.recursive-search", "file-view.recursive-search"),
                ("ui.type-to-search", "file-view.type-to-search"),
            ]
        );

        let yazi = load_text(&TestPath::new("search-yazi"), "[keys]\npreset = \"yazi\"\n")
            .expect("the yazi preset should load");
        assert!(!yazi.config.browser.type_to_search());

        let explicit = load_text(
            &TestPath::new("search-yazi-explicit"),
            "[keys]\npreset = \"yazi\"\n[file-view]\ntype-to-search = true\n",
        )
        .expect("the explicit flag should win");
        assert!(explicit.config.browser.type_to_search());
    }

    #[test]
    fn an_invalid_browser_value_falls_back_and_warns() {
        let path = TestPath::new("browser-invalid");
        let loaded =
            load_text(&path, "[file-view]\nsort = \"nope\"\nzoom = 99\ntile-width = 999\nwrap = \"truncate\"\n")
                .expect("the browser config should load with warnings");
        assert_eq!(loaded.warnings.len(), 4);
        assert_eq!(loaded.config.browser.sort(), crate::browser::SortMode::Name);
        assert_eq!(loaded.config.browser.zoom(), 0);
        assert_eq!(loaded.config.browser.layout().tile_width(), 20);
        assert_eq!(loaded.config.browser.layout().wrap(), crate::browser::geometry::WrapMode::None);
    }

    #[test]
    fn invalid_string_values_are_printed_on_one_safe_line() {
        let path = TestPath::new("escaped-warning");
        let loaded =
            load_text(&path, "[appearance]\nname = \"bad\\nname\"\n").expect("the config should load with a warning");
        let message = loaded.warnings.first().map(ToString::to_string).unwrap_or_default();
        assert!(!message.contains('\n'), "the warning stays on one line: {message:?}");
        assert!(message.contains("'bad\\nname'"), "the control character is escaped: {message:?}");
    }

    #[test]
    fn warning_order_is_deterministic() {
        let path = TestPath::new("warning-order");
        let loaded =
            load_text(&path, "[appearance]\nmode = \"blue\"\nname = \"not-a-theme\"\nzzz = true\naaa = true\n")
                .expect("the config should load with warnings");
        let paths: Vec<_> = loaded.warnings.iter().map(ConfigWarning::setting_path).collect();
        assert_eq!(paths, ["appearance.aaa", "appearance.mode", "appearance.name", "appearance.zzz"]);
    }

    #[test]
    fn invalid_toml_and_duplicate_keys_fail_the_load() {
        let path = TestPath::new("invalid-toml");
        let error = load_text(&path, "[theme\nname = \"github\"\n").expect_err("invalid TOML should fail");
        assert!(matches!(error, ConfigError::Parse { .. }));
        assert!(error.to_string().contains(&path.path.to_string_lossy().into_owned()));

        let duplicate = TestPath::new("duplicate");
        let error = load_text(&duplicate, "[appearance]\nname = \"github\"\nname = \"dracula\"\n")
            .expect_err("duplicate keys should fail");
        assert!(matches!(error, ConfigError::Parse { .. }));
    }

    #[test]
    fn invalid_utf8_fails_the_load() {
        let path = TestPath::new("invalid-utf8");
        path.write_bytes(&[0xff, 0xfe]).expect("the config file should be written");
        let error = load_with_environment(None, &environment_for(&path.path)).expect_err("invalid UTF-8 should fail");
        assert!(matches!(error, ConfigError::Utf8 { .. }));
    }

    #[test]
    fn a_valid_built_in_name_keeps_its_slug() {
        let name = ThemeName::parse("github").expect("the built-in theme should parse");
        assert_eq!(name.as_str(), "github");
    }

    #[test]
    fn terminal_settings_load_and_the_legacy_ui_height_moves() {
        let path = TestPath::new("terminal");
        let loaded = load_text(
            &path,
            "[terminal]\nheight = 20\ninside-file-view = false\nscrollback-mb = 4\ntheme-sync = false\nkeep-open-on-exit = false\npaste-on-drop = false\nopen-at-home = true\nshell = \"/bin/fish\"\n",
        )
        .expect("the terminal section loads");
        let terminal = loaded.config.terminal;
        assert_eq!(terminal.height(), 20);
        assert!(!terminal.inside_file_view());
        assert_eq!(terminal.scrollback_mb(), 4);
        assert!(!terminal.theme_sync());
        assert!(!terminal.keep_open_on_exit());
        assert!(!terminal.paste_on_drop());
        assert!(terminal.open_at_home());
        assert_eq!(terminal.shell(), "/bin/fish");
        assert_eq!(loaded.warnings, Vec::new());

        let legacy = load_text(&path, "[ui]\nterminal-height = 9\n").expect("the legacy key loads");
        assert_eq!(legacy.config.terminal.height(), 9);
        assert!(
            legacy.warnings.iter().any(|warning| matches!(warning, ConfigWarning::MovedSetting { from, to } if from == "ui.terminal-height" && to == "terminal.height")),
            "the legacy spelling warns: {:?}",
            legacy.warnings
        );
    }

    #[test]
    fn layout_and_behavior_warnings_name_the_real_defaults() {
        let path = TestPath::new("real-fallbacks");
        let loaded = load_text(
            &path,
            "[file-view]\ntile-width = 999\nwrap = \"soft\"\n[behavior]\nwheel-step = 999\n[status-bar]\nalign = \"middle\"\n",
        )
        .expect("the invalid values should fall back");
        let warnings = loaded.warnings.clone();
        let fallback = |setting: &str| {
            warnings
                .iter()
                .find_map(|warning| match warning {
                    ConfigWarning::InvalidValue { setting: path, fallback, .. } if path == setting => {
                        Some(fallback.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no warning for {setting}: {warnings:?}"))
        };
        assert_eq!(fallback("file-view.tile-width"), "20", "the layout default wins over the hardcoded text");
        assert_eq!(fallback("file-view.wrap"), "'none'");
        assert!(fallback("behavior.wheel-step").starts_with("1 (range 1..="), "the range is named");
        assert_eq!(fallback("status-bar.align"), "'right'", "the status default wins");
    }

    #[test]
    fn invalid_view_and_type_search_use_the_preset_fallback() {
        let path = TestPath::new("preset-fallback");
        let loaded =
            load_text(&path, "[file-view]\nview = \"mosaic\"\ntype-to-search = \"maybe\"\n[keys]\npreset = \"yazi\"\n")
                .expect("the invalid values should fall back after the preset");
        assert_eq!(loaded.config.browser.view(), BrowserView::List);
        assert!(!loaded.config.browser.type_to_search());
        assert_eq!(loaded.warnings.len(), 2);
        for warning in &loaded.warnings {
            let ConfigWarning::InvalidValue { fallback, .. } = warning else {
                panic!("{warning:?}");
            };
            if fallback.contains("list") {
                assert_eq!(fallback, "'list'");
            } else {
                assert_eq!(fallback, "false");
            }
        }
    }

    #[test]
    fn context_menu_parse_warnings_name_the_setting_and_fallback() {
        let path = TestPath::new("context-warnings");
        let loaded = load_text(
            &path,
            "[context-menu.layout]\nfiles = [\"nope\", 7]\n[context-menu]\n\n[[context-menu.command]]\nid = \"x\"\nrun = \"true\"\ntargets = \"every\"\nfolder = \"here\"\nmode = \"now\"\nsurfaces = [\"files\", \"space\"]\n",
        )
        .expect("the document should load");
        let invalid: Vec<(&str, &str)> = loaded
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                ConfigWarning::InvalidValue { setting, fallback, .. } => Some((setting.as_str(), fallback.as_str())),
                _ => None,
            })
            .collect();
        assert!(invalid.iter().any(|(setting, _)| *setting == "context-menu.layout.files"), "{invalid:?}");
        assert!(invalid.iter().any(|(setting, _)| setting.ends_with(".targets")), "{invalid:?}");
        assert!(invalid.iter().any(|(setting, _)| setting.ends_with(".folder")), "{invalid:?}");
        assert!(
            invalid.iter().any(|(setting, _)| {
                Path::new(setting).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("mode"))
            }),
            "{invalid:?}"
        );
        assert!(invalid.iter().any(|(setting, _)| setting.ends_with(".surfaces")), "{invalid:?}");
        assert!(invalid.iter().any(|(_, fallback)| *fallback == "each"));
        assert!(invalid.iter().any(|(_, fallback)| *fallback == "parent"));
        assert!(invalid.iter().any(|(_, fallback)| *fallback == "background"));
    }

    #[test]
    fn a_non_table_context_layout_warns() {
        let path = TestPath::new("context-layout");
        let loaded = load_text(&path, "[context-menu]\nlayout = \"wide\"\n").expect("the document should load");
        assert!(loaded.warnings.iter().any(|warning| matches!(
            warning,
            ConfigWarning::InvalidValue { setting, .. } if setting == "context-menu.layout"
        )));
    }

    #[test]
    fn a_relative_xdg_base_loads_with_a_warning() {
        let path = TestPath::new("relative-xdg");
        path.write("[appearance]\nname = \"github\"\n").expect("write");
        let home = path.path.with_extension("home");
        fs::create_dir_all(&home).expect("home");
        let environment = ConfigEnvironment {
            xdg_config_home: Some(PathBuf::from("relative/config")),
            home: Some(home.clone()),
            tfm_config: None,
        };
        let loaded = load_with_environment(None, &environment).expect("the home default should load");
        assert_eq!(loaded.location.path, home.join(".config/tfm/config.toml"));
        assert!(loaded.warnings.iter().any(|warning| warning.setting_path() == "XDG_CONFIG_HOME"));
        let _ = fs::remove_dir_all(home);
    }
}
