//! tfm's typed startup configuration.
//!
//! The config module resolves one source path, reads TOML, and applies each
//! supported setting independently. It does not import `OpenTUI` or own any
//! mutable application state.
//!
//! ## Sources
//!
//! - `--config FILE` or `-c FILE` has the highest priority.
//! - `TFM_CONFIG` comes next.
//! - `$XDG_CONFIG_HOME/tfm/config.toml` is the XDG default.
//! - `$HOME/.config/tfm/config.toml` is the home-directory fallback.
//!
//! ## Validation and fallback
//!
//! - A missing default file uses defaults.
//! - A missing file selected by the user is fatal.
//! - A TOML syntax or UTF-8 error is fatal.
//! - An invalid individual value falls back without discarding other valid
//!   settings.
//! - Unknown settings and unsupported sections produce non-fatal warnings.
//! - Warnings are sorted by their exact setting path.
//!
//! `[appearance]` carries the theme name, mode, every flat color override, the
//! interface style, the transparent-background mode, the scrim style and
//! strength, and the icon style, transparency, presentation mode, and effect
//! settings.
//! `[file-view]`, `[sidebar]`, `[behavior]`, `[preview]`, `[terminal]`,
//! `[status-bar]`, `[advanced]`, `[performance]`, `[notifications]`, `[fun]`,
//! `[keys]`, and `[context-menu]` each have their own schema rows. A setting
//! with no row produces an exact warning instead of being silently dropped.

pub mod advanced;
pub mod animation;
pub mod behavior;
pub mod browser;
pub mod context_menu;
mod fallback;
pub mod fun;
pub(crate) mod loader;
pub mod notification;
mod path;
pub mod performance;
pub mod preview;
pub mod schema;
pub mod scrim;
pub(crate) mod settings;
pub mod sidebar;
pub mod size_units;
pub mod status_bar;
pub mod terminal;
mod ui;
mod warning;
pub mod writer;

pub use crate::icons::effect::{
    ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_BLOCK_RANGE, ICON_EFFECT_INTENSITY_DEFAULT, ICON_EFFECT_INTENSITY_RANGE,
    ICON_EFFECT_SPREAD_DEFAULT, ICON_EFFECT_SPREAD_RANGE, IconEffect, IconEffectChange, IconEffectDirection,
    IconEffectSettings,
};
pub use crate::thumbs::CacheMode;
pub use crate::thumbs::{THUMBNAIL_FILE_CAP_DEFAULT, THUMBNAIL_FILE_CAP_MAX, THUMBNAIL_FILE_CAP_MIN};
pub use advanced::{AdvancedSettings, OverlayCorner};
pub use animation::{
    AnimationField, AnimationKey, AnimationSettings, AnimationSpec, AnimationSurface, AnimationValue, Ease, SlideDir,
};
pub use behavior::{
    BehaviorSettings, DOUBLE_CLICK_MS_DEFAULT, DOUBLE_CLICK_MS_RANGE, DRAG_THRESHOLD_CELLS_DEFAULT,
    DRAG_THRESHOLD_CELLS_RANGE, LOADING_DELAY_MS_DEFAULT, LOADING_DELAY_MS_RANGE, PERSIST_UNDO_DEFAULT,
    RESIZE_EDGES_DEFAULT, RESTORE_SESSION_DEFAULT, SMOOTH_SCROLL_MS_DEFAULT, SMOOTH_SCROLL_MS_RANGE,
    SMOOTH_SCROLLING_DEFAULT, WHEEL_STEP_DEFAULT, WHEEL_STEP_RANGE,
};
pub use browser::{BrowserSettings, BrowserView, ThumbnailFit, UnknownThumbnailFit};
pub use context_menu::{
    BuiltinCommand, CommandFolder, CommandMode, CommandTargets, ContextMenuSettings, CustomCommand, CustomCommandId,
    EntryId, MenuCommand, MenuEntry, MenuSurface, Submenu, SubmenuId,
};
pub use fun::{FUN_INTENSITY_DEFAULT, FUN_INTENSITY_RANGE, FunChange, FunKey, FunSettings, PostEffect, PostLook};
pub use loader::{Config, ConfigError, LoadedConfig, load_startup, load_with_environment};
pub use notification::{
    DESKTOP_NOTICE_DEFAULT, DesktopNoticePolicy, NOTIFICATION_ANIMATION_DEFAULT, NOTIFICATION_DURATION_DEFAULT,
    NOTIFICATION_DURATION_RANGE, NotificationDuration, NotificationSettings,
};
pub use path::{ConfigEnvironment, ConfigLocation, ConfigOrigin, ConfigPathError, resolve_config_path};
pub use performance::{
    ARCHIVE_INDEX_CACHE_DEFAULT, ICON_CACHE_DEFAULT, PerformanceSettings, STREAMED_LOADING_DEFAULT,
    THUMBNAIL_CACHE_DEFAULT, THUMBNAIL_FILE_CAP_DEFAULT_MIB, THUMBNAIL_FILE_CAP_RANGE, THUMBNAILS_DEFAULT,
    WINDOWED_RENDERING_DEFAULT,
};
pub use preview::{
    EntryStyle, InfoMode, MarkdownStyle, PREVIEW_WIDTH_DEFAULT, PREVIEW_WIDTH_RANGE, PreviewSettings, TreeStyle,
};
pub use scrim::{
    SCRIM_STRENGTH_DEFAULT, SCRIM_STRENGTH_RANGE, ScrimPlan, ScrimSettings, ScrimShade, ScrimStyle, UnknownScrimStyle,
};
pub use sidebar::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_RANGE, SidebarSettings, SidebarTitle, TitlePosition};
pub use size_units::SizeUnits;
pub use status_bar::{
    Alignment, BarPosition, CountStyle, STATUS_PADDING_DEFAULT, STATUS_PADDING_RANGE, StatusBarSettings, StatusClick,
    StatusSurface, TRANSIENT_MS_DEFAULT, TRANSIENT_MS_RANGE,
};
pub use terminal::{
    TERMINAL_HEIGHT_DEFAULT, TERMINAL_HEIGHT_RANGE, TERMINAL_SCROLLBACK_MB_DEFAULT, TERMINAL_SCROLLBACK_MB_RANGE,
    TerminalSettings,
};
pub use ui::{TransparentBg, UiSettings, UiStyle, UnknownTransparentBg, UnknownUiStyle};
pub use warning::ConfigWarning;
