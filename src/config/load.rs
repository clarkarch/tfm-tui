//! Find, read, and validate the active TOML config file.

use super::model::{Config, ConfigLoad, ConfigOrigin, ConfigSource, ConfigValue, ConfigWarning};
use super::schema::{self, SHOW_HIDDEN_KEY, SORT_DIRECTION_KEY, SORT_KEY};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Keep every path that may select the active config file.
#[derive(Debug, Clone)]
pub struct ConfigRequest {
    command_line: Option<PathBuf>,
    environment: Option<OsString>,
    xdg_config_home: Option<OsString>,
    home_directory: Option<PathBuf>,
    current_directory: PathBuf,
}

impl ConfigRequest {
    /// Keep the paths needed to find a config file.
    #[must_use]
    pub fn new(current_directory: impl Into<PathBuf>) -> Self {
        Self {
            command_line: None,
            environment: None,
            xdg_config_home: None,
            home_directory: None,
            current_directory: current_directory.into(),
        }
    }

    /// Read the usual environment and home-directory config locations.
    #[must_use]
    pub fn from_environment(current_directory: impl Into<PathBuf>) -> Self {
        Self {
            command_line: None,
            environment: env::var_os("TFM_CONFIG"),
            xdg_config_home: env::var_os("XDG_CONFIG_HOME"),
            home_directory: env::home_dir(),
            current_directory: current_directory.into(),
        }
    }

    /// Select the config file requested with `--config`.
    #[must_use]
    pub fn with_command_line_path(mut self, path: Option<PathBuf>) -> Self {
        self.command_line = path;
        self
    }

    /// Select the config file named by `TFM_CONFIG`.
    #[must_use]
    pub fn with_environment_path(mut self, path: Option<OsString>) -> Self {
        self.environment = path;
        self
    }

    /// Select the XDG config root named by `XDG_CONFIG_HOME`.
    #[must_use]
    pub fn with_xdg_config_home(mut self, path: Option<OsString>) -> Self {
        self.xdg_config_home = path;
        self
    }

    /// Select the home directory used for the default config path.
    #[must_use]
    pub fn with_home_directory(mut self, path: Option<PathBuf>) -> Self {
        self.home_directory = path;
        self
    }
}

/// Explain why tfm could not load config.
#[derive(Debug)]
pub enum ConfigError {
    /// The config file could not be read.
    Read {
        /// The config file path.
        path: PathBuf,
        /// The underlying I/O failure.
        source: io::Error,
    },
    /// The config file was not valid TOML.
    Parse {
        /// The config file path.
        path: PathBuf,
        /// The TOML parser failure.
        source: toml::de::Error,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(formatter, "cannot read config file '{}': {source}", path.to_string_lossy())
            }
            Self::Parse { path, source } => {
                write!(formatter, "cannot parse config file '{}': {source}", path.to_string_lossy())
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
        }
    }
}

/// Find and load the active config file.
///
/// # Errors
///
/// Return [`ConfigError`] when a selected file cannot be read or parsed.
pub fn load(request: &ConfigRequest) -> Result<ConfigLoad, ConfigError> {
    let selected = select_source(request);
    let Some(selected) = selected else {
        return Ok(ConfigLoad::Defaults { config: schema::default_config(), source: ConfigSource::BuiltIn });
    };

    let source = ConfigSource::File { path: selected.path.clone(), origin: selected.origin };
    let text = match fs::read_to_string(&selected.path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !selected.required => {
            return Ok(ConfigLoad::Defaults { config: schema::default_config(), source });
        }
        Err(source) => return Err(ConfigError::Read { path: selected.path, source }),
    };

    let raw = toml::from_str::<RawConfig>(&text)
        .map_err(|source| ConfigError::Parse { path: selected.path.clone(), source })?;
    let (config, warnings) = validate_raw(raw);
    Ok(ConfigLoad::Loaded { config, source, warnings })
}

#[derive(Debug)]
struct SelectedSource {
    path: PathBuf,
    origin: ConfigOrigin,
    required: bool,
}

fn select_source(request: &ConfigRequest) -> Option<SelectedSource> {
    if let Some(path) = &request.command_line {
        return Some(SelectedSource {
            path: resolve_path(path, &request.current_directory),
            origin: ConfigOrigin::CommandLine,
            required: true,
        });
    }

    if let Some(path) = request.environment.as_ref().filter(|value| !value.is_empty()) {
        return Some(SelectedSource {
            path: resolve_path(Path::new(path), &request.current_directory),
            origin: ConfigOrigin::Environment,
            required: true,
        });
    }

    if let Some(path) = request
        .xdg_config_home
        .as_ref()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(SelectedSource {
            path: path.join("tfm").join("config.toml"),
            origin: ConfigOrigin::Xdg,
            required: false,
        });
    }

    request.home_directory.as_ref().map(|home| SelectedSource {
        path: resolve_path(&home.join(".config").join("tfm").join("config.toml"), &request.current_directory),
        origin: ConfigOrigin::Home,
        required: false,
    })
}

fn resolve_path(path: &Path, current_directory: &Path) -> PathBuf {
    if path.is_absolute() { path.to_path_buf() } else { current_directory.join(path) }
}

#[derive(Debug, Deserialize)]
struct RawConfig {
    browser: Option<toml::Value>,
    #[serde(flatten)]
    unknown: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Deserialize)]
struct RawBrowser {
    show_hidden: Option<toml::Value>,
    sort: Option<toml::Value>,
    sort_direction: Option<toml::Value>,
    #[serde(flatten)]
    unknown: BTreeMap<String, toml::Value>,
}

fn validate_raw(raw: RawConfig) -> (Config, Vec<ConfigWarning>) {
    let mut config = schema::default_config();
    let mut warnings = Vec::new();

    if let Some(browser) = raw.browser {
        match RawBrowser::deserialize(browser) {
            Ok(browser) => {
                apply_optional_value(&mut config, SHOW_HIDDEN_KEY, browser.show_hidden, &mut warnings);
                apply_optional_value(&mut config, SORT_KEY, browser.sort, &mut warnings);
                apply_optional_value(&mut config, SORT_DIRECTION_KEY, browser.sort_direction, &mut warnings);
                for (name, value) in browser.unknown {
                    collect_unknown(&format!("browser.{name}"), &value, &mut warnings);
                }
            }
            Err(error) => warnings.push(ConfigWarning {
                key: "browser".to_owned(),
                message: format!("expected a table; ignored ({error})"),
            }),
        }
    }

    for (name, value) in raw.unknown {
        collect_unknown(&name, &value, &mut warnings);
    }

    warnings.sort_by(|left, right| left.key.cmp(&right.key));
    (config, warnings)
}

fn apply_optional_value(config: &mut Config, key: &str, value: Option<toml::Value>, warnings: &mut Vec<ConfigWarning>) {
    let Some(value) = value else {
        return;
    };
    let Some(field) = schema::field_for_key(key) else {
        warnings.push(ConfigWarning { key: key.to_owned(), message: "unknown setting; ignored".to_owned() });
        return;
    };

    match field.value.validate(&value) {
        Ok(value) => {
            if !apply_value(config, key, value) {
                warnings.push(ConfigWarning {
                    key: key.to_owned(),
                    message: "the validated value did not match the schema; ignored".to_owned(),
                });
            }
        }
        Err(message) => {
            warnings.push(ConfigWarning { key: key.to_owned(), message: format!("{message}; using the default") });
        }
    }
}

fn collect_unknown(key: &str, value: &toml::Value, warnings: &mut Vec<ConfigWarning>) {
    if let Some(table) = value.as_table() {
        if table.is_empty() {
            warnings.push(ConfigWarning { key: key.to_owned(), message: "unknown setting; ignored".to_owned() });
            return;
        }
        for (name, value) in table {
            collect_unknown(&format!("{key}.{name}"), value, warnings);
        }
        return;
    }

    warnings.push(ConfigWarning { key: key.to_owned(), message: "unknown setting; ignored".to_owned() });
}

fn apply_value(config: &mut Config, key: &str, value: ConfigValue) -> bool {
    match (key, value) {
        (SHOW_HIDDEN_KEY, ConfigValue::Boolean(value)) => {
            config.set_show_hidden(value);
            true
        }
        (SORT_KEY, ConfigValue::Sort(value)) => {
            config.set_sort_mode(value);
            true
        }
        (SORT_DIRECTION_KEY, ConfigValue::SortDirection(value)) => {
            config.set_sort_direction(value);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigError, ConfigOrigin, ConfigRequest, load};
    use crate::config::model::SortDirection;
    use crate::config::schema::SHOW_HIDDEN_KEY;
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempFile {
        path: PathBuf,
    }

    impl TempFile {
        fn new(label: &str, contents: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!("tfm-config-{label}-{}-{id}-{timestamp}", std::process::id()));
            fs::write(&path, contents).expect("test config should be written");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn request(current_directory: &Path) -> ConfigRequest {
        ConfigRequest::new(current_directory).with_xdg_config_home(None).with_home_directory(None)
    }

    #[test]
    fn loads_valid_values() {
        let file =
            TempFile::new("valid", "[browser]\nshow_hidden = true\nsort = \"size\"\nsort_direction = \"descending\"\n");
        let loaded = load(&request(Path::new("/")).with_command_line_path(Some(file.path().to_path_buf())))
            .expect("config should load");

        assert!(loaded.config().browser().show_hidden());
        assert_eq!(loaded.config().browser().sort().mode.as_str(), "size");
        assert_eq!(loaded.config().browser().sort().direction, SortDirection::Descending);
        assert_eq!(loaded.warnings(), &[]);
    }

    #[test]
    fn keeps_valid_values_when_one_value_is_invalid() {
        let file = TempFile::new("partial", "[browser]\nshow_hidden = \"yes\"\nsort = \"size\"\n");
        let loaded = load(&request(Path::new("/")).with_command_line_path(Some(file.path().to_path_buf())))
            .expect("config should load");

        assert!(!loaded.config().browser().show_hidden());
        assert_eq!(loaded.config().browser().sort().mode.as_str(), "size");
        assert_eq!(loaded.warnings().len(), 1);
        assert_eq!(loaded.warnings()[0].key, SHOW_HIDDEN_KEY);
    }

    #[test]
    fn falls_back_for_an_unsupported_sort_choice() {
        let file = TempFile::new("invalid-choice", "[browser]\nsort = \"date\"\nshow_hidden = true\n");
        let loaded = load(&request(Path::new("/")).with_command_line_path(Some(file.path().to_path_buf())))
            .expect("config should load");

        assert_eq!(loaded.config().browser().sort().mode.as_str(), "name");
        assert!(loaded.config().browser().show_hidden());
        assert_eq!(loaded.warnings().len(), 1);
        assert_eq!(loaded.warnings()[0].key, "browser.sort");
    }

    #[test]
    fn falls_back_when_the_browser_group_has_the_wrong_shape() {
        let file = TempFile::new("invalid-group", "browser = 4\n");
        let loaded = load(&request(Path::new("/")).with_command_line_path(Some(file.path().to_path_buf())))
            .expect("config should load");

        assert!(!loaded.config().browser().show_hidden());
        assert_eq!(loaded.warnings().len(), 1);
        assert_eq!(loaded.warnings()[0].key, "browser");
    }

    #[test]
    fn warns_about_unknown_keys_and_tables() {
        let file = TempFile::new("unknown", "[browser]\nshow_hidden = true\nunknown = 4\n\n[other]\nvalue = true\n");
        let loaded = load(&request(Path::new("/")).with_command_line_path(Some(file.path().to_path_buf())))
            .expect("config should load");

        assert_eq!(loaded.warnings().len(), 2);
        assert_eq!(loaded.warnings()[0].key, "browser.unknown");
        assert_eq!(loaded.warnings()[1].key, "other.value");
    }

    #[test]
    fn rejects_invalid_toml() {
        let file = TempFile::new("syntax", "[browser\nshow_hidden = true\n");
        let error = load(&request(Path::new("/")).with_command_line_path(Some(file.path().to_path_buf())))
            .expect_err("invalid TOML should fail");

        assert!(matches!(error, ConfigError::Parse { .. }));
    }

    #[test]
    fn rejects_a_missing_explicit_file() {
        let missing = std::env::temp_dir().join("tfm-config-missing-explicit-file");
        let error = load(&request(Path::new("/")).with_command_line_path(Some(missing)))
            .expect_err("missing config should fail");

        assert!(matches!(error, ConfigError::Read { .. }));
    }

    #[test]
    fn uses_defaults_when_the_default_file_is_missing() {
        let missing = std::env::temp_dir().join("tfm-config-missing-default-file");
        let loaded = load(&request(Path::new("/")).with_xdg_config_home(Some(OsString::from(missing))))
            .expect("missing default config should be fine");

        assert_eq!(loaded.warnings(), &[]);
        assert!(matches!(loaded.source(), super::ConfigSource::File { origin: ConfigOrigin::Xdg, .. }));
    }

    #[test]
    fn command_line_path_wins_over_the_environment_path() {
        let command_line = TempFile::new("command-line", "[browser]\nshow_hidden = true\n");
        let environment = TempFile::new("environment", "[browser]\nshow_hidden = false\n");
        let loaded = load(
            &request(Path::new("/"))
                .with_command_line_path(Some(command_line.path().to_path_buf()))
                .with_environment_path(Some(environment.path().as_os_str().to_owned())),
        )
        .expect("config should load");

        assert!(loaded.config().browser().show_hidden());
        assert!(matches!(loaded.source(), super::ConfigSource::File { origin: ConfigOrigin::CommandLine, .. }));
    }

    #[test]
    fn environment_path_wins_over_the_default_path() {
        let environment = TempFile::new("environment-precedence", "[browser]\nshow_hidden = true\n");
        let default = TempFile::new("default-precedence", "[browser]\nshow_hidden = false\n");
        let loaded = load(
            &request(Path::new("/"))
                .with_environment_path(Some(environment.path().as_os_str().to_owned()))
                .with_home_directory(Some(default.path().to_path_buf())),
        )
        .expect("config should load");

        assert!(loaded.config().browser().show_hidden());
        assert!(matches!(loaded.source(), super::ConfigSource::File { origin: ConfigOrigin::Environment, .. }));
    }

    #[test]
    fn ignores_an_empty_environment_path() {
        let home = std::env::temp_dir().join("tfm-config-empty-environment-home");
        let loaded =
            load(&request(Path::new("/")).with_environment_path(Some(OsString::new())).with_home_directory(Some(home)))
                .expect("missing default config should be fine");

        assert!(!loaded.config().browser().show_hidden());
        assert!(matches!(loaded.source(), super::ConfigSource::File { origin: ConfigOrigin::Home, .. }));
    }
}
