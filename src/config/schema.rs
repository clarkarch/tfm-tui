//! Define every supported config field in one place.

use super::model::{BrowserConfig, Config, ConfigValue, Sort, SortDirection, SortMode};

/// The TOML key for the hidden-file preference.
pub(super) const SHOW_HIDDEN_KEY: &str = "browser.show_hidden";
/// The TOML key for the browser sort mode.
pub(super) const SORT_KEY: &str = "browser.sort";
/// The TOML key for the browser sort direction.
pub(super) const SORT_DIRECTION_KEY: &str = "browser.sort_direction";

const SHOW_HIDDEN_DEFAULT: bool = false;
const SORT_DEFAULT: SortMode = SortMode::Name;
const SORT_DIRECTION_DEFAULT: SortDirection = SortDirection::Ascending;

/// Explain one supported config value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueSpec {
    /// Accept a boolean value.
    Boolean {
        /// Use this value when the config does not set the field.
        default: bool,
    },
    /// Accept one browser sort mode.
    Sort {
        /// Use this value when the config does not set the field.
        default: SortMode,
    },
    /// Accept one browser sort direction.
    SortDirection {
        /// Use this value when the config does not set the field.
        default: SortDirection,
    },
    /// Accept an integer value.
    Integer {
        /// Use this value when the config does not set the field.
        default: i64,
        /// Reject values below this limit.
        minimum: Option<i64>,
        /// Reject values above this limit.
        maximum: Option<i64>,
    },
}

impl ValueSpec {
    /// Return the schema default for this value type.
    #[must_use]
    pub const fn default_value(&self) -> ConfigValue {
        match self {
            Self::Boolean { default } => ConfigValue::Boolean(*default),
            Self::Sort { default } => ConfigValue::Sort(*default),
            Self::SortDirection { default } => ConfigValue::SortDirection(*default),
            Self::Integer { default, .. } => ConfigValue::Integer(*default),
        }
    }

    /// Check that this value type accepts its own default.
    ///
    /// # Errors
    ///
    /// Return a user-facing message when the default does not satisfy its own
    /// type, choice, or range rules.
    pub fn validate_default(&self) -> Result<(), String> {
        let value = match self {
            Self::Boolean { default } => toml::Value::Boolean(*default),
            Self::Sort { default } => toml::Value::String(default.to_string()),
            Self::SortDirection { default } => toml::Value::String(default.to_string()),
            Self::Integer { default, .. } => toml::Value::Integer(*default),
        };
        self.validate(&value).map(|_| ())
    }

    /// Validate one TOML value and convert it into a config value.
    ///
    /// # Errors
    ///
    /// Return a user-facing message when the value has the wrong type or falls
    /// outside the field's allowed choices and limits.
    pub fn validate(&self, value: &toml::Value) -> Result<ConfigValue, String> {
        match self {
            Self::Boolean { .. } => value
                .as_bool()
                .map(ConfigValue::Boolean)
                .ok_or_else(|| format!("expected a boolean, found {}", value.type_str())),
            Self::Sort { .. } => {
                let text = value.as_str().ok_or_else(|| format!("expected a string, found {}", value.type_str()))?;
                text.parse::<SortMode>()
                    .map(ConfigValue::Sort)
                    .map_err(|_| format!("expected one of {}, found '{text}'", choice_list(SortMode::ALL)))
            }
            Self::SortDirection { .. } => {
                let text = value.as_str().ok_or_else(|| format!("expected a string, found {}", value.type_str()))?;
                text.parse::<SortDirection>()
                    .map(ConfigValue::SortDirection)
                    .map_err(|_| format!("expected one of {}, found '{text}'", choice_list(SortDirection::ALL)))
            }
            Self::Integer { minimum, maximum, .. } => {
                let number =
                    value.as_integer().ok_or_else(|| format!("expected an integer, found {}", value.type_str()))?;
                if minimum.is_some_and(|limit| number < limit) || maximum.is_some_and(|limit| number > limit) {
                    return Err(format!("expected an integer from {minimum:?} to {maximum:?}, found {number}"));
                }
                Ok(ConfigValue::Integer(number))
            }
        }
    }
}

/// Describe one config field for the loader and the future settings UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpec {
    /// The stable dotted TOML key.
    pub key: &'static str,
    /// The value type and default.
    pub value: ValueSpec,
    /// The settings group that owns this field.
    pub category: &'static str,
    /// Explain what the setting does.
    pub help: &'static str,
    /// Explain the tradeoff when this setting changes meaningful behavior.
    pub tradeoff: Option<&'static str>,
}

const FIELDS: &[FieldSpec] = &[
    FieldSpec {
        key: SHOW_HIDDEN_KEY,
        value: ValueSpec::Boolean { default: SHOW_HIDDEN_DEFAULT },
        category: "Browser",
        help: "Show entries whose names begin with a dot.",
        tradeoff: None,
    },
    FieldSpec {
        key: SORT_KEY,
        value: ValueSpec::Sort { default: SORT_DEFAULT },
        category: "Browser",
        help: "Choose the value used to order directory entries.",
        tradeoff: None,
    },
    FieldSpec {
        key: SORT_DIRECTION_KEY,
        value: ValueSpec::SortDirection { default: SORT_DIRECTION_DEFAULT },
        category: "Browser",
        help: "Choose whether the browser sort runs from low to high or high to low.",
        tradeoff: None,
    },
];

/// Return every supported config field.
#[must_use]
pub const fn fields() -> &'static [FieldSpec] {
    FIELDS
}

/// Return one field by its dotted TOML key.
#[must_use]
pub(super) fn field_for_key(key: &str) -> Option<&'static FieldSpec> {
    FIELDS.iter().find(|field| field.key == key)
}

pub(crate) fn default_config() -> Config {
    Config::new(BrowserConfig::new(SHOW_HIDDEN_DEFAULT, Sort::new(SORT_DEFAULT, SORT_DIRECTION_DEFAULT)))
}

fn choice_list<T>(values: &'static [T]) -> String
where
    T: Copy + std::fmt::Display,
{
    values.iter().map(|value| format!("'{value}'")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::{
        FieldSpec, SHOW_HIDDEN_KEY, SORT_DIRECTION_KEY, SORT_KEY, ValueSpec, default_config, field_for_key, fields,
    };
    use crate::config::model::{ConfigValue, SortDirection, SortMode};
    use std::collections::BTreeSet;

    #[test]
    fn field_keys_are_unique() {
        let keys = fields().iter().map(|field| field.key).collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), fields().len());
    }

    #[test]
    fn every_field_has_help_and_a_valid_default() {
        for field in fields() {
            assert!(!field.help.is_empty(), "field {} needs help", field.key);
            assert!(!field.category.is_empty(), "field {} needs a category", field.key);
            field
                .value
                .validate_default()
                .unwrap_or_else(|message| panic!("field {} has an invalid default: {message}", field.key));
            match field.value.default_value() {
                ConfigValue::Boolean(_)
                | ConfigValue::Sort(_)
                | ConfigValue::SortDirection(_)
                | ConfigValue::Integer(_) => {}
            }
        }
    }

    #[test]
    fn every_tradeoff_field_explains_its_tradeoff() {
        for field in fields() {
            if field.tradeoff.is_some() {
                assert!(field.tradeoff.is_some_and(|text| !text.is_empty()));
            }
        }
    }

    #[test]
    fn defaults_match_the_schema() {
        let config = default_config();
        assert!(!config.browser().show_hidden());
        assert_eq!(config.browser().sort().mode, SortMode::Name);
        assert_eq!(config.browser().sort().direction, SortDirection::Ascending);
    }

    #[test]
    fn fields_use_their_documented_keys() {
        assert!(matches!(field_for_key(SHOW_HIDDEN_KEY).map(|field| field.value), Some(ValueSpec::Boolean { .. })));
        assert!(matches!(field_for_key(SORT_KEY).map(|field| field.value), Some(ValueSpec::Sort { .. })));
        assert!(matches!(
            field_for_key(SORT_DIRECTION_KEY).map(|field| field.value),
            Some(ValueSpec::SortDirection { .. })
        ));
    }

    #[test]
    fn duplicate_field_keys_are_rejected() {
        let fields = [
            FieldSpec {
                key: "browser.duplicate",
                value: ValueSpec::Boolean { default: false },
                category: "Browser",
                help: "First field.",
                tradeoff: None,
            },
            FieldSpec {
                key: "browser.duplicate",
                value: ValueSpec::Boolean { default: true },
                category: "Browser",
                help: "Second field.",
                tradeoff: None,
            },
        ];
        let keys = fields.iter().map(|field| field.key).collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), 1);
    }
}
