//! Resolve where tfm loads its configuration file.

use std::env;
use std::fmt;
use std::path::{Path, PathBuf};

/// The environment values that affect config source resolution.
///
/// Production code reads these from the process environment. Tests build the
/// snapshot directly so they never depend on the machine's real paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigEnvironment {
    /// The XDG configuration base directory.
    pub xdg_config_home: Option<PathBuf>,
    /// The user's home directory.
    pub home: Option<PathBuf>,
    /// The path selected by `TFM_CONFIG`.
    pub tfm_config: Option<PathBuf>,
}

impl ConfigEnvironment {
    /// Read the current process environment.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            xdg_config_home: env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            home: env::var_os("HOME").map(PathBuf::from),
            tfm_config: env::var_os("TFM_CONFIG").map(PathBuf::from),
        }
    }
}

/// Explain why tfm cannot determine a config path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigPathError {
    /// `XDG_CONFIG_HOME` was relative.
    RelativeXdgConfigHome {
        /// The rejected base directory.
        path: PathBuf,
    },
    /// Neither `XDG_CONFIG_HOME` nor `HOME` is available.
    DefaultLocationUnavailable,
}

impl fmt::Display for ConfigPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RelativeXdgConfigHome { path } => {
                write!(formatter, "XDG_CONFIG_HOME must be an absolute path, got {}", quoted_path(path))
            }
            Self::DefaultLocationUnavailable => {
                formatter.write_str("cannot determine the default config location without XDG_CONFIG_HOME or HOME")
            }
        }
    }
}

impl std::error::Error for ConfigPathError {}

/// A non-fatal config path problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigPathWarning {
    /// `XDG_CONFIG_HOME` was relative and was ignored.
    RelativeXdgConfigHome {
        /// The rejected base directory.
        path: PathBuf,
    },
}

impl fmt::Display for ConfigPathWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RelativeXdgConfigHome { path } => {
                write!(formatter, "XDG_CONFIG_HOME must be absolute; ignoring {}", quoted_path(path))
            }
        }
    }
}

/// Where the selected config path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigOrigin {
    /// The path came from `--config` or `-c`.
    CommandLine,
    /// The path came from `TFM_CONFIG`.
    Environment,
    /// The path came from the XDG or home-directory default.
    Default,
}

/// The selected config file and its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLocation {
    /// The config file path.
    pub path: PathBuf,
    /// The source that selected the path.
    pub origin: ConfigOrigin,
}

/// Resolve the config path using the documented source priority.
///
/// The command-line path wins over `TFM_CONFIG`. The environment path wins
/// over the XDG and home-directory defaults. Empty path values are ignored.
///
/// # Errors
///
/// Return [`ConfigPathError`] when `XDG_CONFIG_HOME` is relative or no
/// default config location can be determined.
pub fn resolve_config_path(
    command_line: Option<&Path>,
    environment: &ConfigEnvironment,
) -> Result<ConfigLocation, ConfigPathError> {
    resolve_config_path_with_warnings(command_line, environment).map(|(location, _)| location)
}

/// Resolve the config path and report ignored environment values.
///
/// A relative `XDG_CONFIG_HOME` is ignored with a warning and the home default
/// is used instead.
///
/// # Errors
///
/// Return [`ConfigPathError::DefaultLocationUnavailable`] when a relative
/// `XDG_CONFIG_HOME` leaves no absolute home fallback.
pub(crate) fn resolve_config_path_with_warnings(
    command_line: Option<&Path>,
    environment: &ConfigEnvironment,
) -> Result<(ConfigLocation, Vec<ConfigPathWarning>), ConfigPathError> {
    let mut warnings = Vec::new();
    if let Some(path) = command_line.filter(|path| !path.as_os_str().is_empty()) {
        return Ok((ConfigLocation { path: path.to_owned(), origin: ConfigOrigin::CommandLine }, warnings));
    }

    if let Some(path) = environment.tfm_config.as_deref().filter(|path| !path.as_os_str().is_empty()) {
        return Ok((ConfigLocation { path: path.to_owned(), origin: ConfigOrigin::Environment }, warnings));
    }

    if let Some(base) = environment.xdg_config_home.as_deref().filter(|path| !path.as_os_str().is_empty()) {
        if base.is_absolute() {
            return Ok((
                ConfigLocation { path: base.join("tfm").join("config.toml"), origin: ConfigOrigin::Default },
                warnings,
            ));
        }
        warnings.push(ConfigPathWarning::RelativeXdgConfigHome { path: base.to_owned() });
    }

    if let Some(home) = environment.home.as_deref().filter(|path| !path.as_os_str().is_empty()) {
        return Ok((
            ConfigLocation {
                path: home.join(".config").join("tfm").join("config.toml"),
                origin: ConfigOrigin::Default,
            },
            warnings,
        ));
    }

    Err(ConfigPathError::DefaultLocationUnavailable)
}

/// Format a path without losing non-UTF-8 bytes.
pub(crate) fn quoted_path(path: &Path) -> String {
    let mut output = String::from("'");
    if let Some(text) = path.to_str() {
        for character in text.chars() {
            match character {
                '\\' => output.push_str("\\\\"),
                '\'' => output.push_str("\\'"),
                other => output.push(other),
            }
        }
    } else {
        for &byte in path.as_os_str().as_encoded_bytes() {
            match byte {
                b'\\' => output.push_str("\\\\"),
                b'\'' => output.push_str("\\'"),
                0x20..=0x7e => output.push(char::from(byte)),
                other => {
                    use std::fmt::Write;
                    let _ = write!(output, "\\x{other:02x}");
                }
            }
        }
    }
    output.push('\'');
    output
}

#[cfg(test)]
mod tests {
    use super::{ConfigEnvironment, ConfigOrigin, ConfigPathError, resolve_config_path};
    use std::path::{Path, PathBuf};

    fn environment() -> ConfigEnvironment {
        ConfigEnvironment {
            xdg_config_home: Some(PathBuf::from("/xdg")),
            home: Some(PathBuf::from("/home/example")),
            tfm_config: Some(PathBuf::from("/environment.toml")),
        }
    }

    #[test]
    fn the_command_line_path_wins_over_every_other_source() {
        let location = resolve_config_path(Some(Path::new("/command-line.toml")), &environment())
            .expect("the command-line path should resolve");
        assert_eq!(location.path, PathBuf::from("/command-line.toml"));
        assert_eq!(location.origin, ConfigOrigin::CommandLine);
    }

    #[test]
    fn the_environment_path_wins_over_the_default_path() {
        let location = resolve_config_path(None, &environment()).expect("the environment path should resolve");
        assert_eq!(location.path, PathBuf::from("/environment.toml"));
        assert_eq!(location.origin, ConfigOrigin::Environment);
    }

    #[test]
    fn the_xdg_path_wins_over_the_home_path() {
        let mut environment = environment();
        environment.tfm_config = None;
        let location = resolve_config_path(None, &environment).expect("the XDG path should resolve");
        assert_eq!(location.path, PathBuf::from("/xdg/tfm/config.toml"));
        assert_eq!(location.origin, ConfigOrigin::Default);
    }

    #[test]
    fn the_home_path_is_the_fallback() {
        let mut environment = environment();
        environment.tfm_config = None;
        environment.xdg_config_home = None;
        let location = resolve_config_path(None, &environment).expect("the home path should resolve");
        assert_eq!(location.path, PathBuf::from("/home/example/.config/tfm/config.toml"));
        assert_eq!(location.origin, ConfigOrigin::Default);
    }

    #[test]
    fn empty_environment_paths_are_ignored() {
        let environment = ConfigEnvironment {
            xdg_config_home: Some(PathBuf::new()),
            home: Some(PathBuf::from("/home/example")),
            tfm_config: Some(PathBuf::new()),
        };
        let location = resolve_config_path(None, &environment).expect("the home path should resolve");
        assert_eq!(location.path, PathBuf::from("/home/example/.config/tfm/config.toml"));
    }

    #[test]
    fn a_relative_xdg_base_falls_back_to_home_with_a_warning() {
        let environment = ConfigEnvironment {
            xdg_config_home: Some(PathBuf::from("relative/config")),
            home: Some(PathBuf::from("/home/example")),
            tfm_config: None,
        };
        let (location, warnings) =
            super::resolve_config_path_with_warnings(None, &environment).expect("the home path should resolve");
        assert_eq!(location.path, PathBuf::from("/home/example/.config/tfm/config.toml"));
        assert_eq!(
            warnings,
            vec![super::ConfigPathWarning::RelativeXdgConfigHome { path: PathBuf::from("relative/config") }]
        );
    }

    #[test]
    fn a_relative_xdg_base_without_home_is_rejected() {
        let environment =
            ConfigEnvironment { xdg_config_home: Some(PathBuf::from("relative/config")), home: None, tfm_config: None };
        assert_eq!(resolve_config_path(None, &environment), Err(ConfigPathError::DefaultLocationUnavailable));
    }

    #[test]
    fn a_missing_home_and_xdg_base_is_rejected() {
        let environment = ConfigEnvironment::default();
        assert_eq!(resolve_config_path(None, &environment), Err(ConfigPathError::DefaultLocationUnavailable));
    }
}
