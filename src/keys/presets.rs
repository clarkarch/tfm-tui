//! Keymap presets and the pure binding table they produce.

use super::action::Action;
use crate::config::BrowserView;
use opentui::keymap::{Disposer, KeySequencePart, Keymap, addons};

/// The alias set the presets, config validation, capture, and the live layer share.
pub(crate) const KEY_ALIASES: &[(&str, &str)] =
    &[("enter", "return"), ("esc", "escape"), ("pgdown", "pagedown"), ("pgup", "pageup")];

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

/// The canonical display form of one single-stroke shortcut string.
///
/// The parser installs the same aliases the binding layer uses
/// (`enter`/`return`, `esc`/`escape`, `pgdown`/`pagedown`,
/// `pgup`/`pageup`), so comparing canonical forms keeps conflict detection
/// from missing two bindings on the same physical key. Text that does not
/// expand to exactly one sequence of exactly one part has no canonical form;
/// a comma list and a multi-stroke chord answer `None`.
#[must_use]
pub fn canonical_shortcut(text: &str) -> Option<String> {
    let (keymap, _expanders) = alias_keymap();
    let sequences = keymap.parse_binding(text).ok()?;
    let [sequence]: [Vec<KeySequencePart>; 1] = sequences.try_into().ok()?;
    let [part]: [KeySequencePart; 1] = sequence.try_into().ok()?;
    Some(part.stroke.to_string())
}

/// Parse one configured shortcut into its canonical strokes.
///
/// A comma list flattens to one stroke per listed key. A multi-stroke chord
/// has no single canonical stroke, so it is rejected. Successful parses keep
/// their engine display form, which is what [`canonical_shortcut`] compares.
///
/// # Errors
///
/// Return the engine message when the text does not parse, expands to
/// nothing, or expands to a multi-stroke sequence.
pub(crate) fn parse_shortcut(text: &str) -> Result<Vec<String>, String> {
    let (keymap, _expanders) = alias_keymap();
    let mut strokes = Vec::new();
    for sequence in keymap.parse_binding(text)? {
        match <[KeySequencePart; 1]>::try_from(sequence) {
            Ok([part]) => strokes.push(part.stroke.to_string()),
            Err(_) => {
                return Err(format!("Invalid key \"{text}\": expected a single key stroke"));
            }
        }
    }
    if strokes.is_empty() {
        return Err(format!("Invalid key \"{text}\": unknown key name"));
    }
    Ok(strokes)
}

/// A throwaway keymap that only exists to run the shared expanders.
fn alias_keymap() -> (Keymap<()>, [Disposer; 2]) {
    let keymap = Keymap::<()>::new();
    let expanders = [addons::comma_bindings(&keymap), addons::key_aliases(&keymap, KEY_ALIASES)];
    (keymap, expanders)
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
            (Action::Trash, &["d"]),
            (Action::MoveUp, &["k"]),
            (Action::MoveDown, &["j"]),
            (Action::Parent, &["h", "backspace"]),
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

    /// One entry per stroke that more than one action binds.
    ///
    /// Shortcuts expand the same way the layer expands them, so a comma list
    /// conflicts with each of its keys. A stroke listed twice by one action
    /// has one owner and is not a conflict. The layer does not fall through,
    /// so the first binding in registration order wins.
    #[must_use]
    pub fn conflicts(&self) -> Vec<String> {
        let mut counts: std::collections::BTreeMap<String, Vec<Action>> = std::collections::BTreeMap::new();
        for (action, shortcuts) in self.entries() {
            for shortcut in shortcuts {
                for stroke in parse_shortcut(shortcut).unwrap_or_default() {
                    counts.entry(stroke).or_default().push(action);
                }
            }
        }
        counts
            .into_iter()
            .filter_map(|(shortcut, mut actions)| {
                actions.dedup();
                (actions.len() > 1).then(|| {
                    let names: Vec<&str> = actions.iter().map(|action| action.label()).collect();
                    format!("{shortcut}: {}", names.join(", "))
                })
            })
            .collect()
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
        assert_eq!(table.get(Action::Console), ["ctrl+shift+l"], "the console keeps its default in the yazi preset");
    }

    #[test]
    fn conflicts_name_each_shared_stroke_once() {
        let mut table = BindingTable::defaults();
        table.set(Action::MoveDown, vec!["x".to_owned()]);
        table.set(Action::Copy, vec!["x".to_owned()]);
        let conflicts = table.conflicts();
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert!(conflicts[0].starts_with("x: "), "{conflicts:?}");
    }

    #[test]
    fn one_action_listing_a_stroke_twice_is_not_a_conflict() {
        let mut table = BindingTable::defaults();
        table.set(Action::Quit, vec!["ctrl+q".to_owned(), "ctrl+q".to_owned()]);
        assert!(table.conflicts().is_empty(), "{:?}", table.conflicts());
    }

    #[test]
    fn a_comma_list_conflicts_with_each_key_it_expands_to() {
        let mut table = BindingTable::defaults();
        table.set(Action::Quit, vec!["alt+shift+y,alt+shift+z".to_owned()]);
        table.set(Action::Copy, vec!["alt+shift+z".to_owned()]);
        let conflicts = table.conflicts();
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert!(conflicts[0].starts_with("shift+meta+z: "), "{conflicts:?}");
    }

    #[test]
    fn no_preset_has_a_conflict() {
        for preset in [KeymapPreset::Tfm, KeymapPreset::Yazi] {
            assert!(preset.bindings().conflicts().is_empty(), "{preset:?}");
        }
    }

    #[test]
    fn no_preset_binds_one_canonical_shortcut_to_two_actions() {
        for preset in [KeymapPreset::Tfm, KeymapPreset::Yazi] {
            let mut owners: std::collections::BTreeMap<String, Vec<Action>> = std::collections::BTreeMap::new();
            for (action, shortcuts) in preset.bindings().entries() {
                for shortcut in shortcuts {
                    for stroke in super::parse_shortcut(shortcut).expect("every preset shortcut parses") {
                        let actions = owners.entry(stroke).or_default();
                        if !actions.contains(&action) {
                            actions.push(action);
                        }
                    }
                }
            }
            let conflicts: Vec<_> = owners.iter().filter(|(_, actions)| actions.len() > 1).collect();
            assert!(conflicts.is_empty(), "{preset:?} binds one key twice: {conflicts:?}");
        }
    }

    #[test]
    fn the_yazi_preset_table_is_exactly_the_expected_overrides() {
        let table = KeymapPreset::Yazi.bindings();
        assert_eq!(table.get(Action::Quit), ["q"]);
        assert_eq!(table.get(Action::Copy), ["y"]);
        assert_eq!(table.get(Action::Cut), ["x"]);
        assert_eq!(table.get(Action::Paste), ["p"]);
        assert_eq!(table.get(Action::Rename), ["r"]);
        assert_eq!(table.get(Action::Trash), ["d"]);
        assert_eq!(table.get(Action::MoveUp), ["k"]);
        assert_eq!(table.get(Action::MoveDown), ["j"]);
        assert_eq!(table.get(Action::Open), ["l"]);
        assert_eq!(table.get(Action::Parent), ["h", "backspace"]);
        assert_eq!(table.get(Action::HistoryBack), ["alt+left"], "no documented yazi key, so the TfM default stays");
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
    fn every_preset_shortcut_parses_and_has_a_canonical_form() {
        for preset in [KeymapPreset::Tfm, KeymapPreset::Yazi] {
            for (action, shortcuts) in preset.bindings().entries() {
                for shortcut in shortcuts {
                    assert!(
                        super::parse_shortcut(shortcut).is_ok_and(|canonical| !canonical.is_empty()),
                        "{action:?} binding {shortcut:?} should parse"
                    );
                    assert!(
                        super::canonical_shortcut(shortcut).is_some(),
                        "{action:?} binding {shortcut:?} should have a canonical form"
                    );
                }
            }
        }
    }

    #[test]
    fn canonical_shortcuts_normalize_aliases() {
        assert_eq!(super::canonical_shortcut("enter").as_deref(), Some("enter"));
        assert_eq!(super::canonical_shortcut("return").as_deref(), Some("enter"));
        assert_eq!(super::canonical_shortcut("esc").as_deref(), Some("escape"));
        assert_eq!(super::canonical_shortcut("alt+enter").as_deref(), Some("meta+enter"));
        assert_eq!(super::canonical_shortcut("ctrl+alt+pgdown").as_deref(), Some("ctrl+meta+pagedown"));
    }

    #[test]
    fn canonical_shortcuts_reject_lists_sequences_and_bad_text() {
        assert_eq!(super::canonical_shortcut("ctrl+a,ctrl+b"), None);
        assert_eq!(super::canonical_shortcut("ctrl+"), None);
        assert_eq!(super::canonical_shortcut(""), None);
    }

    #[test]
    fn parse_shortcut_flattens_a_comma_list_and_normalizes_index() {
        assert_eq!(super::parse_shortcut("enter,esc"), Ok(vec!["enter".to_owned(), "escape".to_owned()]));
        assert!(super::parse_shortcut("ctrl+").is_err());
    }

    #[test]
    fn captured_keypad_enter_has_a_canonical_form() {
        let key = opentui::input::KeyEvent::new(opentui::input::KeyCode::Enter, opentui::input::Modifiers::NONE);
        let keypad = opentui::input::KeyEvent { keypad: true, ..key };
        let captured = opentui::keymap::Stroke::from_event(&keypad).to_string();
        assert_eq!(captured, "kpenter");
        assert_eq!(super::canonical_shortcut(&captured).as_deref(), Some("kpenter"));
        assert_eq!(super::parse_shortcut(&captured), Ok(vec!["kpenter".to_owned()]));
    }
}
