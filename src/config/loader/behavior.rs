//! Loading for the `[behavior]` section.
//!
//! Split out of the loader so the parent keeps only the document walk and
//! the final snapshot.

use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, SettingValue, validate};
use crate::config::warning::ConfigWarning;
use toml::Value;

/// The interaction thresholds still being loaded from `[behavior]`.
#[derive(Default)]
pub(super) struct BehaviorLoading {
    pub(super) double_click_ms: Option<u16>,
    pub(super) drag_threshold_cells: Option<u16>,
    pub(super) loading_delay_ms: Option<u16>,
    pub(super) wheel_step: Option<u16>,
    pub(super) smooth_scrolling: Option<bool>,
    pub(super) smooth_scroll_ms: Option<u16>,
    pub(super) restore_session: Option<bool>,
    pub(super) resize_edges: Option<bool>,
    pub(super) persist_undo: Option<bool>,
}

impl BehaviorLoading {
    /// Build the validated behavior snapshot from the loaded values.
    pub(super) fn resolve(&self) -> crate::config::BehaviorSettings {
        crate::config::BehaviorSettings::new(
            self.double_click_ms.unwrap_or(crate::config::DOUBLE_CLICK_MS_DEFAULT),
            self.drag_threshold_cells.unwrap_or(crate::config::DRAG_THRESHOLD_CELLS_DEFAULT),
            self.loading_delay_ms.unwrap_or(crate::config::LOADING_DELAY_MS_DEFAULT),
            self.wheel_step.unwrap_or(crate::config::WHEEL_STEP_DEFAULT),
            self.smooth_scrolling.unwrap_or(crate::config::SMOOTH_SCROLLING_DEFAULT),
            self.smooth_scroll_ms.unwrap_or(crate::config::SMOOTH_SCROLL_MS_DEFAULT),
            self.restore_session.unwrap_or(crate::config::RESTORE_SESSION_DEFAULT),
            self.resize_edges.unwrap_or(crate::config::RESIZE_EDGES_DEFAULT),
            self.persist_undo.unwrap_or(crate::config::PERSIST_UNDO_DEFAULT),
        )
    }
}

pub(super) fn apply(
    entries: &[(ConfigKey, String, Value)],
    behavior: &mut BehaviorLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Behavior(crate::config::schema::BehaviorKey::SmoothScrolling) => {
                    behavior.smooth_scrolling = Some(enabled);
                }
                ConfigKey::Behavior(crate::config::schema::BehaviorKey::RestoreSession) => {
                    behavior.restore_session = Some(enabled);
                }
                ConfigKey::Behavior(crate::config::schema::BehaviorKey::ResizeEdges) => {
                    behavior.resize_edges = Some(enabled);
                }
                ConfigKey::Behavior(crate::config::schema::BehaviorKey::PersistUndo) => {
                    behavior.persist_undo = Some(enabled);
                }
                _ => {}
            },
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    match config_key {
                        ConfigKey::Behavior(crate::config::schema::BehaviorKey::DoubleClickMs) => {
                            behavior.double_click_ms = Some(size);
                        }
                        ConfigKey::Behavior(crate::config::schema::BehaviorKey::DragThresholdCells) => {
                            behavior.drag_threshold_cells = Some(size);
                        }
                        ConfigKey::Behavior(crate::config::schema::BehaviorKey::LoadingDelayMs) => {
                            behavior.loading_delay_ms = Some(size);
                        }
                        ConfigKey::Behavior(crate::config::schema::BehaviorKey::WheelStep) => {
                            behavior.wheel_step = Some(size);
                        }
                        ConfigKey::Behavior(crate::config::schema::BehaviorKey::SmoothScrollMs) => {
                            behavior.smooth_scroll_ms =
                                Some(crate::config::behavior::BehaviorSettings::clamp_smooth_ms(size));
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
