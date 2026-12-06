//! Key capture accessors, press, resolve, and effects.
//!
//! Invariants: only an open menu can capture, and registration diagnostics are
//! one list replaced whole on every reload. A shortcut that fails to parse
//! keeps its row visible with the engine message instead of a binding that
//! never fires.

use super::{ShellEffect, ShellMode, ShellState};
use crate::config::writer::ConfigChange;

impl ShellState {
    /// The running keybinding configuration.
    pub(crate) const fn key_config(&self) -> &crate::keys::config::KeyConfig {
        &self.key_config
    }

    /// Every shortcut that the last layer registration could not parse.
    ///
    /// Each entry pairs the action with the engine message. The list is
    /// replaced whole on every reload; an action without an entry parses.
    #[must_use]
    pub(crate) fn binding_errors(&self) -> &[(crate::keys::action::Action, String)] {
        &self.binding_errors
    }

    /// Replace the registration diagnostics with the latest reload's list.
    pub(crate) fn set_binding_errors(&mut self, errors: Vec<(crate::keys::action::Action, String)>) {
        self.binding_errors = errors;
    }

    /// The current key-capture state. Only an open menu can capture.
    pub(crate) fn capture(&self) -> &crate::keys::capture::CaptureState {
        const IDLE: crate::keys::capture::CaptureState = crate::keys::capture::CaptureState::Idle;
        match &self.mode {
            ShellMode::Menu { capture, .. } => capture,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => &IDLE,
        }
    }

    /// The capture state of the open menu, when one is open.
    pub(super) fn capture_mut(&mut self) -> Option<&mut crate::keys::capture::CaptureState> {
        match &mut self.mode {
            ShellMode::Menu { capture, .. } => Some(capture),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }
    /// Record one pressed key for the active capture.
    pub(crate) fn capture_press(&mut self, shortcut: String) -> Vec<ShellEffect> {
        let occupant = self.key_config.binding_table().owner_of(&shortcut);
        let Some(capture) = self.capture_mut() else {
            return Vec::new();
        };
        let effect = crate::keys::capture::transition(
            capture,
            crate::keys::capture::CaptureEvent::Pressed { shortcut, occupant },
        );
        self.apply_capture_effect(effect)
    }

    /// Resolve a capture conflict or cancel the capture.
    pub(crate) fn capture_resolve(&mut self, event: crate::keys::capture::CaptureEvent) -> Vec<ShellEffect> {
        let Some(capture) = self.capture_mut() else {
            return Vec::new();
        };
        let effect = crate::keys::capture::transition(capture, event);
        self.apply_capture_effect(effect)
    }

    pub(super) fn apply_capture_effect(&mut self, effect: crate::keys::capture::CaptureEffect) -> Vec<ShellEffect> {
        use crate::keys::capture::CaptureEffect;
        let ShellMode::Menu { settings, .. } = &self.mode else {
            return vec![ShellEffect::MenuChanged];
        };
        let theme_settings = settings.theme_settings().clone();
        match effect {
            CaptureEffect::None => vec![ShellEffect::MenuChanged],
            CaptureEffect::Binding { action, shortcuts } => {
                self.key_config.set_binding(action, shortcuts.clone());
                vec![
                    ShellEffect::MenuChanged,
                    ShellEffect::SettingChanged {
                        settings: theme_settings,
                        change: ConfigChange::Binding { action, shortcuts },
                    },
                ]
            }
            CaptureEffect::Swap { occupant, shortcut, action } => {
                let remaining: Vec<String> = self
                    .key_config
                    .binding_table()
                    .get(occupant)
                    .iter()
                    .filter(|candidate| {
                        crate::keys::presets::canonical_shortcut(candidate).as_deref()
                            != crate::keys::presets::canonical_shortcut(&shortcut).as_deref()
                    })
                    .cloned()
                    .collect();
                self.key_config.set_binding(occupant, remaining.clone());
                self.key_config.set_binding(action, vec![shortcut.clone()]);
                vec![
                    ShellEffect::MenuChanged,
                    ShellEffect::SettingChanged {
                        settings: theme_settings.clone(),
                        change: ConfigChange::Binding { action: occupant, shortcuts: remaining },
                    },
                    ShellEffect::SettingChanged {
                        settings: theme_settings,
                        change: ConfigChange::Binding { action, shortcuts: vec![shortcut] },
                    },
                ]
            }
        }
    }
}
