//! The `[behavior]` schema rows and their validation.
//!
//! Split out of the parent so the cross-surface interaction settings keep one
//! home as the schema grows.

use super::{
    ConfigKey, SettingKind, SettingSpec, SettingsCategory, SettingsPresentation, ValidationError, validate_size,
};
use crate::config::{DOUBLE_CLICK_MS_RANGE, WHEEL_STEP_RANGE};
use toml::Value;

/// One cross-surface interaction threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BehaviorKey {
    /// The double-click window in milliseconds.
    DoubleClickMs,
    /// The movement in cells before a press becomes a drag.
    DragThresholdCells,
    /// The delay before the loading placeholder paints.
    LoadingDelayMs,
    /// The wheel step per notch.
    WheelStep,
    /// Whether wheel and focus scrolls glide.
    SmoothScrolling,
    /// The drain budget for one scroll burst in milliseconds.
    SmoothScrollMs,
    /// Whether the last session is restored on startup.
    RestoreSession,
    /// Whether the region edges show their drag handles.
    ResizeEdges,
    /// Whether undo and redo are persisted across restarts.
    PersistUndo,
}

pub(super) const DOUBLE_CLICK_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::DoubleClickMs),
    section: "behavior",
    toml_key: "double-click-ms",
    kind: SettingKind::Integer,
    label: "Double-click window",
    category: SettingsCategory::Behavior,
    default_text: "300",
    help: "Milliseconds between two clicks that open an item, from 100 to 2000.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const DRAG_THRESHOLD_CELLS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::DragThresholdCells),
    section: "behavior",
    toml_key: "drag-threshold-cells",
    kind: SettingKind::Integer,
    label: "Drag threshold",
    category: SettingsCategory::Behavior,
    default_text: "1",
    help: "Cells of movement before a press becomes a drag, from 1 to 5.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const LOADING_DELAY_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::LoadingDelayMs),
    section: "behavior",
    toml_key: "loading-delay-ms",
    kind: SettingKind::Integer,
    label: "Loading delay",
    category: SettingsCategory::Behavior,
    default_text: "150",
    help: "Delay before the loading screen appears, from 0 to 5000; 0 shows it at once and a large value keeps the old listing.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const WHEEL_STEP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::WheelStep),
    section: "behavior",
    toml_key: "wheel-step",
    kind: SettingKind::Integer,
    label: "Wheel step",
    category: SettingsCategory::Behavior,
    default_text: "1",
    help: "Wheel notch step, from 1 to 20: rows in list view, cells in grid view.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const SMOOTH_SCROLLING_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::SmoothScrolling),
    section: "behavior",
    toml_key: "smooth-scrolling",
    kind: SettingKind::Boolean,
    label: "Smooth scrolling",
    category: SettingsCategory::Behavior,
    default_text: "false",
    help: "Glide wheel notches and focus reveals instead of jumping.",
    tradeoff: Some("Needs a wheel step of two or more to read as motion; a one-cell notch still jumps."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const SMOOTH_SCROLL_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::SmoothScrollMs),
    section: "behavior",
    toml_key: "smooth-scroll-ms",
    kind: SettingKind::Integer,
    label: "Smooth scroll duration",
    category: SettingsCategory::Behavior,
    default_text: "160",
    help: "How long a scroll takes to settle, from 0 to 800; 0 is instant.",
    tradeoff: Some("A longer time spreads the scroll and feels softer."),
    presentation: SettingsPresentation::Choice,
    gate: Some(super::SettingGate { key: ConfigKey::Behavior(BehaviorKey::SmoothScrolling), allowed: &["true"] }),
};

pub(super) const RESTORE_SESSION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::RestoreSession),
    section: "behavior",
    toml_key: "restore-session",
    kind: SettingKind::Boolean,
    label: "Restore session",
    category: SettingsCategory::Behavior,
    default_text: "false",
    help: "Reopen the last session's tabs on startup.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const RESIZE_EDGES_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::ResizeEdges),
    section: "behavior",
    toml_key: "resize-edges",
    kind: SettingKind::Boolean,
    label: "Mouse resize",
    category: SettingsCategory::Behavior,
    default_text: "true",
    help: "Drag the sidebar, preview, and terminal edges to resize them.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const PERSIST_UNDO_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::PersistUndo),
    section: "behavior",
    toml_key: "persist-undo",
    kind: SettingKind::Boolean,
    label: "Persistent undo",
    category: SettingsCategory::Behavior,
    default_text: "false",
    help: "Keep undo and redo across restarts for seven days.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) fn validate(key: BehaviorKey, value: &Value) -> Result<super::SettingValue, ValidationError> {
    match key {
        BehaviorKey::DoubleClickMs => validate_size(value, DOUBLE_CLICK_MS_RANGE, ValidationError::double_click_ms),
        BehaviorKey::DragThresholdCells => {
            validate_size(value, crate::config::DRAG_THRESHOLD_CELLS_RANGE, ValidationError::drag_threshold_cells)
        }
        BehaviorKey::LoadingDelayMs => {
            validate_size(value, crate::config::LOADING_DELAY_MS_RANGE, ValidationError::loading_delay_ms)
        }
        BehaviorKey::WheelStep => validate_size(value, WHEEL_STEP_RANGE, ValidationError::wheel_step),
        BehaviorKey::SmoothScrolling => match value.as_bool() {
            Some(enabled) => Ok(super::SettingValue::Boolean(enabled)),
            None => Err(ValidationError::behavior_smooth_scrolling()),
        },
        BehaviorKey::SmoothScrollMs => {
            validate_size(value, crate::config::SMOOTH_SCROLL_MS_RANGE, ValidationError::behavior_smooth_scroll_ms)
        }
        BehaviorKey::RestoreSession => match value.as_bool() {
            Some(enabled) => Ok(super::SettingValue::Boolean(enabled)),
            None => Err(ValidationError::restore_session()),
        },
        BehaviorKey::ResizeEdges => match value.as_bool() {
            Some(enabled) => Ok(super::SettingValue::Boolean(enabled)),
            None => Err(ValidationError::resize_edges()),
        },
        BehaviorKey::PersistUndo => match value.as_bool() {
            Some(enabled) => Ok(super::SettingValue::Boolean(enabled)),
            None => Err(ValidationError::persist_undo()),
        },
    }
}
