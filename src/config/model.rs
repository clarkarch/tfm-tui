//! Keep the immutable config values and their public types together.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Choose how the browser sorts directory entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortMode {
    /// Sort by entry name.
    Name,
    /// Sort by entry size.
    Size,
    /// Sort by modification time.
    Modified,
    /// Sort by file extension.
    Type,
}

impl SortMode {
    /// Every sort mode in settings-menu order.
    pub const ALL: &'static [Self] = &[Self::Name, Self::Size, Self::Modified, Self::Type];

    /// Return the stable config spelling for this sort mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Modified => "modified",
            Self::Type => "type",
        }
    }

    /// Return the direction that feels natural for this sort mode.
    #[must_use]
    pub const fn natural_direction(self) -> SortDirection {
        match self {
            Self::Name | Self::Type => SortDirection::Ascending,
            Self::Size | Self::Modified => SortDirection::Descending,
        }
    }
}

impl fmt::Display for SortMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for SortMode {
    type Err = InvalidChoice;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "name" => Ok(Self::Name),
            "size" => Ok(Self::Size),
            "modified" => Ok(Self::Modified),
            "type" => Ok(Self::Type),
            _ => Err(InvalidChoice),
        }
    }
}

/// Explain that a config choice did not match a supported value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidChoice;

impl fmt::Display for InvalidChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("unsupported config choice")
    }
}

impl std::error::Error for InvalidChoice {}

/// Choose whether a browser sort runs from low to high or high to low.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortDirection {
    /// Sort from low to high.
    Ascending,
    /// Sort from high to low.
    Descending,
}

impl SortDirection {
    /// Every sort direction in settings-menu order.
    pub const ALL: &'static [Self] = &[Self::Ascending, Self::Descending];

    /// Return the stable config spelling for this sort direction.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "ascending",
            Self::Descending => "descending",
        }
    }
}

impl fmt::Display for SortDirection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for SortDirection {
    type Err = InvalidChoice;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "ascending" => Ok(Self::Ascending),
            "descending" => Ok(Self::Descending),
            _ => Err(InvalidChoice),
        }
    }
}

/// Keep one browser sort mode and direction together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    /// Choose the value used for ordering.
    pub mode: SortMode,
    /// Choose the direction of that ordering.
    pub direction: SortDirection,
}

impl Sort {
    /// Keep one sort mode and direction together.
    #[must_use]
    pub const fn new(mode: SortMode, direction: SortDirection) -> Self {
        Self { mode, direction }
    }
}

/// Keep the browser settings loaded from config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserConfig {
    show_hidden: bool,
    sort: Sort,
}

impl BrowserConfig {
    pub(crate) const fn new(show_hidden: bool, sort: Sort) -> Self {
        Self { show_hidden, sort }
    }

    /// Return whether hidden entries should appear.
    #[must_use]
    pub const fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    /// Return the browser sort.
    #[must_use]
    pub const fn sort(&self) -> Sort {
        self.sort
    }

    pub(crate) fn set_show_hidden(&mut self, show_hidden: bool) {
        self.show_hidden = show_hidden;
    }

    pub(crate) fn set_sort(&mut self, sort: Sort) {
        self.sort = sort;
    }
}

/// Keep one immutable snapshot of every supported config value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    browser: BrowserConfig,
}

impl Config {
    pub(crate) const fn new(browser: BrowserConfig) -> Self {
        Self { browser }
    }

    /// Return the browser settings.
    #[must_use]
    pub const fn browser(&self) -> &BrowserConfig {
        &self.browser
    }

    pub(crate) fn set_show_hidden(&mut self, show_hidden: bool) {
        self.browser.set_show_hidden(show_hidden);
    }

    pub(crate) fn set_sort_mode(&mut self, mode: SortMode) {
        let direction = self.browser.sort().direction;
        self.browser.set_sort(Sort::new(mode, direction));
    }

    pub(crate) fn set_sort_direction(&mut self, direction: SortDirection) {
        let mode = self.browser.sort().mode;
        self.browser.set_sort(Sort::new(mode, direction));
    }
}

/// Keep one validated config value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValue {
    /// Keep a boolean value.
    Boolean(bool),
    /// Keep a browser sort mode.
    Sort(SortMode),
    /// Keep a browser sort direction.
    SortDirection(SortDirection),
    /// Keep an integer value.
    Integer(i64),
}

impl fmt::Display for ConfigValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean(value) => write!(formatter, "{value}"),
            Self::Sort(value) => write!(formatter, "{value}"),
            Self::SortDirection(value) => write!(formatter, "{value}"),
            Self::Integer(value) => write!(formatter, "{value}"),
        }
    }
}

/// Explain where the loaded config came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    /// No config file was available, so tfm used its built-in defaults.
    BuiltIn,
    /// Read a config file from one known source.
    File {
        /// The config file path.
        path: PathBuf,
        /// Explain why tfm selected this file.
        origin: ConfigOrigin,
    },
}

impl ConfigSource {
    /// Return the selected file path when one exists.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::BuiltIn => None,
            Self::File { path, .. } => Some(path),
        }
    }

    /// Return the source label shown by the placeholder.
    #[must_use]
    pub fn description(&self) -> String {
        match self {
            Self::BuiltIn => "built-in defaults".to_owned(),
            Self::File { path, origin } => {
                let origin = origin.description();
                format!("{origin} '{}'", path.to_string_lossy())
            }
        }
    }
}

impl fmt::Display for ConfigSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.description())
    }
}

/// Explain why tfm selected one config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigOrigin {
    /// The user selected the file with `--config`.
    CommandLine,
    /// The user selected the file with `TFM_CONFIG`.
    Environment,
    /// The user selected the file through `XDG_CONFIG_HOME`.
    Xdg,
    /// The user selected the file through the home directory.
    Home,
}

impl ConfigOrigin {
    /// Return the short source label.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::CommandLine => "command-line config",
            Self::Environment => "environment config",
            Self::Xdg => "XDG config",
            Self::Home => "home config",
        }
    }
}

/// Explain one ignored or repaired config value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWarning {
    /// The exact TOML key that caused the warning.
    pub key: String,
    /// Explain what tfm did with the value.
    pub message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.key, self.message)
    }
}

/// Keep one config load result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLoad {
    /// No config file existed, so tfm used schema defaults.
    Defaults {
        /// The validated defaults.
        config: Config,
        /// Explain which default path was checked.
        source: ConfigSource,
    },
    /// tfm read and validated one config file.
    Loaded {
        /// The validated config values.
        config: Config,
        /// Explain which file was read.
        source: ConfigSource,
        /// Explain any ignored or repaired values.
        warnings: Vec<ConfigWarning>,
    },
}

impl ConfigLoad {
    /// Return the validated config snapshot.
    #[must_use]
    pub const fn config(&self) -> &Config {
        match self {
            Self::Defaults { config, .. } | Self::Loaded { config, .. } => config,
        }
    }

    /// Return the selected config source.
    #[must_use]
    pub const fn source(&self) -> &ConfigSource {
        match self {
            Self::Defaults { source, .. } | Self::Loaded { source, .. } => source,
        }
    }

    /// Return the warnings produced while loading config.
    #[must_use]
    pub fn warnings(&self) -> &[ConfigWarning] {
        match self {
            Self::Defaults { .. } => &[],
            Self::Loaded { warnings, .. } => warnings,
        }
    }
}
