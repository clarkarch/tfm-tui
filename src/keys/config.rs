//! The validated `[keys]` config snapshot.

use super::action::Action;
use super::presets::{BindingTable, KeymapPreset};

/// One complete keybinding configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConfig {
    preset: KeymapPreset,
    overrides: Vec<(Action, Vec<String>)>,
}

impl Default for KeyConfig {
    fn default() -> Self {
        Self { preset: KeymapPreset::Tfm, overrides: Vec::new() }
    }
}

impl KeyConfig {
    /// Build a key config from a preset and validated overrides.
    #[must_use]
    pub fn new(preset: KeymapPreset, overrides: Vec<(Action, Vec<String>)>) -> Self {
        Self { preset, overrides }
    }

    /// The selected preset.
    #[must_use]
    pub const fn preset(&self) -> KeymapPreset {
        self.preset
    }

    /// The validated overrides.
    #[must_use]
    pub fn overrides(&self) -> &[(Action, Vec<String>)] {
        &self.overrides
    }

    /// Change one action's binding list.
    pub fn set_binding(&mut self, action: Action, shortcuts: Vec<String>) {
        if let Some((_, existing)) = self.overrides.iter_mut().find(|(candidate, _)| *candidate == action) {
            *existing = shortcuts;
        } else {
            self.overrides.push((action, shortcuts));
        }
    }

    /// Resolve the final binding table.
    #[must_use]
    pub fn binding_table(&self) -> BindingTable {
        let mut table = self.preset.bindings();
        for (action, shortcuts) in &self.overrides {
            table.set(*action, shortcuts.clone());
        }
        table
    }
}

#[cfg(test)]
mod tests {
    use super::KeyConfig;
    use crate::keys::action::Action;
    use crate::keys::presets::KeymapPreset;

    #[test]
    fn overrides_apply_on_top_of_the_preset() {
        let mut config = KeyConfig::new(KeymapPreset::Yazi, Vec::new());
        assert_eq!(config.binding_table().get(Action::Quit), ["ctrl+q", "q"]);
        config.set_binding(Action::Quit, vec!["ctrl+q".to_owned()]);
        assert_eq!(config.binding_table().get(Action::Quit), ["ctrl+q"]);
    }

    #[test]
    fn an_empty_override_list_unbinds_the_action() {
        let mut config = KeyConfig::default();
        config.set_binding(Action::Quit, Vec::new());
        assert_eq!(config.binding_table().get(Action::Quit).len(), 0);
    }
}
