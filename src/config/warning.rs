//! Typed warnings for invalid config values and unknown settings.

use std::fmt;

/// One non-fatal config problem.
///
/// Every warning names the exact setting and the fallback that tfm used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigWarning {
    /// A supported setting had an invalid value.
    InvalidValue {
        /// The full setting path, such as `appearance.mode`.
        setting: String,
        /// The invalid value in a safe, readable form.
        value: String,
        /// The expected value form.
        expected: String,
        /// The fallback that tfm used.
        fallback: String,
    },
    /// A setting is not part of the current schema.
    UnknownSetting {
        /// The full setting path.
        setting: String,
    },
    /// A legacy section/key pair that moved to a surface section.
    MovedSetting {
        /// The legacy full setting path.
        from: String,
        /// The current full setting path.
        to: String,
    },
    /// A config section is not implemented in this slice.
    UnsupportedSection {
        /// The unsupported section name.
        section: String,
    },
}

impl ConfigWarning {
    /// The setting path used to order warnings deterministically.
    #[must_use]
    pub fn setting_path(&self) -> &str {
        match self {
            Self::InvalidValue { setting, .. } | Self::UnknownSetting { setting } => setting,
            Self::MovedSetting { from, .. } => from,
            Self::UnsupportedSection { section } => section,
        }
    }
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidValue { setting, value, expected, fallback } => write!(
                formatter,
                "config warning: invalid value for '{setting}': {value}; expected {expected}; using {fallback}"
            ),
            Self::UnknownSetting { setting } => {
                write!(formatter, "config warning: unknown setting '{setting}'; ignored")
            }
            Self::MovedSetting { from, to } => {
                write!(formatter, "config warning: '{from}' moved to '{to}'; update the file, saving migrates it")
            }
            Self::UnsupportedSection { section } => {
                write!(formatter, "config warning: unsupported config section '{section}'; ignored")
            }
        }
    }
}

impl std::error::Error for ConfigWarning {}

#[cfg(test)]
mod tests {
    use super::ConfigWarning;

    #[test]
    fn warning_text_names_the_setting_value_and_fallback() {
        let warning = ConfigWarning::InvalidValue {
            setting: "appearance.mode".to_owned(),
            value: "'blue'".to_owned(),
            expected: "one of dark, light, system".to_owned(),
            fallback: "'dark'".to_owned(),
        };
        assert_eq!(
            warning.to_string(),
            "config warning: invalid value for 'appearance.mode': 'blue'; expected one of dark, light, system; using 'dark'"
        );
    }

    #[test]
    fn unknown_settings_have_a_stable_message() {
        let warning = ConfigWarning::UnknownSetting { setting: "appearance.notAKey".to_owned() };
        assert_eq!(warning.to_string(), "config warning: unknown setting 'appearance.notAKey'; ignored");
        assert_eq!(warning.setting_path(), "appearance.notAKey");
    }
}
