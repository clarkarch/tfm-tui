//! Keymap presets and the pure binding table they produce.

use super::action::Action;
use crate::config::BrowserView;
use opentui::keymap::Stroke;
use opentui::prelude::KeyEvent;

/// The named keymap preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeymapPreset {
    /// The canonical tfm bindings.
    #[default]
    Tfm,
    /// Common yazi-style bindings.
    Yazi,
}

impl KeymapPreset {
    /// Parse a preset name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "tfm" => Some(Self::Tfm),
            "yazi" => Some(Self::Yazi),
            _ => None,
        }
    }

    /// The config name of this preset.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tfm => "tfm",
            Self::Yazi => "yazi",
        }
    }

    /// The startup view implied by this preset.
    #[must_use]
    pub const fn browser_view(self) -> BrowserView {
        match self {
            Self::Tfm => BrowserView::Grid,
            Self::Yazi => BrowserView::List,
        }
    }

    /// Whether type-to-search is disabled by this preset.
    #[must_use]
    pub const fn disables_type_to_search(self) -> bool {
        matches!(self, Self::Yazi)
    }

    /// The canonical browsing preferences this preset starts from.
    #[must_use]
    pub fn default_preferences(self) -> crate::browser::Preferences {
        crate::browser::Preferences {
            show_hidden: false,
            sort: crate::browser::SortMode::Name,
            direction: crate::browser::SortDirection::Ascending,
            zoom: 0,
            view: self.browser_view(),
        }
    }

    /// Build the binding table for this preset.
    #[must_use]
    pub fn bindings(self) -> BindingTable {
        match self {
            Self::Tfm => BindingTable::defaults(),
            Self::Yazi => BindingTable::yazi(),
        }
    }
}

/// The canonical display form of one shortcut string.
///
/// The fork accepts aliases (`enter`/`return`, `esc`/`escape`,
/// `control`/`ctrl`); comparing canonical forms keeps conflict detection
/// from missing two bindings on the same physical key.
#[must_use]
pub fn canonical_shortcut(text: &str) -> Option<String> {
    let event = KeyEvent::from_shortcut(text)?;
    Some(Stroke::from_event(&event).to_string())
}

/// A pure table of action to shortcut list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingTable {
    entries: Vec<(Action, Vec<String>)>,
}

impl Default for BindingTable {
    fn default() -> Self {
        Self::defaults()
    }
}

impl BindingTable {
    /// Build the `TfM` default table.
    #[must_use]
    pub fn defaults() -> Self {
        Self { entries: Action::all().map(|action| (action, default_strings(action))).collect() }
    }

    /// Build the Yazi preset table.
    #[must_use]
    pub fn yazi() -> Self {
        let mut table = Self::defaults();
        let overrides: &[(Action, &[&str])] = &[
            (Action::Quit, &["q"]),
            (Action::Copy, &["y"]),
            (Action::Cut, &["x"]),
            (Action::Paste, &["p"]),
            (Action::Rename, &["r"]),
            (Action::ToggleSelection, &["s"]),
            (Action::Trash, &["d"]),
            (Action::MoveUp, &["k"]),
            (Action::MoveDown, &["j"]),
            (Action::HistoryBack, &["h"]),
            (Action::Open, &["l"]),
            (Action::Search, &["s", "/", "f"]),
            (Action::ToggleSelection, &["space"]),
        ];
        for (action, shortcuts) in overrides {
            table.set(*action, string_list(shortcuts));
        }
        table
    }

    /// Set the shortcut list for one action.
    pub fn set(&mut self, action: Action, shortcuts: Vec<String>) {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(candidate, _)| *candidate == action) {
            *existing = shortcuts;
        } else {
            self.entries.push((action, shortcuts));
        }
    }

    /// The shortcuts bound to one action.
    #[must_use]
    pub fn get(&self, action: Action) -> &[String] {
        self.entries
            .iter()
            .find(|(candidate, _)| *candidate == action)
            .map_or(&[], |(_, shortcuts)| shortcuts.as_slice())
    }

    /// Every binding in stable action order.
    pub fn entries(&self) -> impl Iterator<Item = (Action, &[String])> {
        self.entries.iter().map(|(action, shortcuts)| (*action, shortcuts.as_slice()))
    }

    /// Find the action that owns one shortcut.
    #[must_use]
    pub fn owner_of(&self, shortcut: &str) -> Option<Action> {
        let wanted = canonical_shortcut(shortcut)?;
        self.entries
            .iter()
            .find(|(_, shortcuts)| {
                shortcuts.iter().any(|candidate| canonical_shortcut(candidate).as_deref() == Some(wanted.as_str()))
            })
            .map(|(action, _)| *action)
    }
}

fn default_strings(action: Action) -> Vec<String> {
    string_list(action.default_bindings())
}

fn string_list(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::{BindingTable, KeymapPreset};
    use crate::config::BrowserView;
    use crate::keys::action::Action;

    #[test]
    fn the_tfm_preset_uses_the_documented_defaults() {
        let table = KeymapPreset::Tfm.bindings();
        assert_eq!(table.get(Action::Quit), ["ctrl+q"]);
        assert_eq!(table.get(Action::Copy), ["ctrl+c"]);
    }

    #[test]
    fn the_yazi_preset_uses_its_keys_and_list_view() {
        let table = KeymapPreset::Yazi.bindings();
        assert_eq!(table.get(Action::Quit), ["q"]);
        assert_eq!(table.get(Action::MoveDown), ["j"]);
        assert_eq!(KeymapPreset::Yazi.browser_view(), BrowserView::List);
        assert!(KeymapPreset::Yazi.disables_type_to_search());
        assert_eq!(table.get(Action::Search), ["s", "/", "f"]);
        assert_eq!(table.get(Action::ToggleSelection), ["space"]);
    }

    #[test]
    fn an_explicit_empty_list_unbinds_an_action() {
        let mut table = BindingTable::defaults();
        table.set(Action::Quit, Vec::new());
        assert_eq!(table.get(Action::Quit).len(), 0);
    }

    #[test]
    fn owner_of_finds_the_current_occupant() {
        let table = BindingTable::defaults();
        assert_eq!(table.owner_of("ctrl+q"), Some(Action::Quit));
        assert_eq!(table.owner_of("ctrl+shift+9"), None);
    }

    #[test]
    fn every_preset_shortcut_parses() {
        for preset in [KeymapPreset::Tfm, KeymapPreset::Yazi] {
            for (action, shortcuts) in preset.bindings().entries() {
                for shortcut in shortcuts {
                    assert!(
                        opentui::input::Shortcut::parse(shortcut).is_some(),
                        "{action:?} binding {shortcut:?} should parse"
                    );
                }
            }
        }
    }
}
