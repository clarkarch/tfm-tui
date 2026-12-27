//! Keymap presets and the pure binding table they produce.
//!
//! The `TfM` table is the canonical default. Yazi and the desktop file-manager
//! presets start from that table and override only their documented differences,
//! so shared bindings keep one owner.

use super::action::Action;
use crate::config::BrowserView;
use opentui::keymap::{Disposer, KeySequencePart, Keymap, addons};

/// The alias set the presets, config validation, capture, and the live layer share.
///
/// The punctuation aliases turn the keymap parser's named tokens (`plus`,
/// `minus`, `period`) into the literal characters a terminal event reports.
pub(crate) const KEY_ALIASES: &[(&str, &str)] = &[
    ("enter", "return"),
    ("esc", "escape"),
    ("del", "delete"),
    ("pgdown", "pagedown"),
    ("pgup", "pageup"),
    ("plus", "+"),
    ("minus", "-"),
    ("period", "."),
];

/// The named keymap preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeymapPreset {
    /// The canonical tfm bindings.
    #[default]
    Tfm,
    /// Windows File Explorer bindings.
    Explorer,
    /// macOS Finder bindings.
    Finder,
    /// GNOME Files bindings.
    Nautilus,
    /// KDE Dolphin bindings.
    Dolphin,
    /// XFCE Thunar bindings.
    Thunar,
    /// Common yazi-style bindings.
    Yazi,
}

impl KeymapPreset {
    /// Every preset in Settings cycle order.
    pub const ALL: [Self; 7] =
        [Self::Tfm, Self::Explorer, Self::Finder, Self::Nautilus, Self::Dolphin, Self::Thunar, Self::Yazi];

    /// Parse a preset name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "tfm" => Some(Self::Tfm),
            "explorer" => Some(Self::Explorer),
            "finder" => Some(Self::Finder),
            "nautilus" => Some(Self::Nautilus),
            "dolphin" => Some(Self::Dolphin),
            "thunar" => Some(Self::Thunar),
            "yazi" => Some(Self::Yazi),
            _ => None,
        }
    }

    /// The config name of this preset.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tfm => "tfm",
            Self::Explorer => "explorer",
            Self::Finder => "finder",
            Self::Nautilus => "nautilus",
            Self::Dolphin => "dolphin",
            Self::Thunar => "thunar",
            Self::Yazi => "yazi",
        }
    }

    /// The label shown in the Settings row.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tfm => "TfM",
            Self::Explorer => "Explorer",
            Self::Finder => "Finder",
            Self::Nautilus => "Nautilus",
            Self::Dolphin => "Dolphin",
            Self::Thunar => "Thunar",
            Self::Yazi => "Yazi",
        }
    }

    /// The startup view implied by this preset.
    #[must_use]
    pub const fn browser_view(self) -> BrowserView {
        match self {
            Self::Yazi => BrowserView::List,
            Self::Tfm | Self::Explorer | Self::Finder | Self::Nautilus | Self::Dolphin | Self::Thunar => {
                BrowserView::Grid
            }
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
            Self::Explorer => BindingTable::explorer(),
            Self::Finder => BindingTable::finder(),
            Self::Nautilus => BindingTable::nautilus(),
            Self::Dolphin => BindingTable::dolphin(),
            Self::Thunar => BindingTable::thunar(),
            Self::Yazi => BindingTable::yazi(),
        }
    }
}

const EXPLORER_OVERRIDES: &[(Action, &[&str])] = &[
    (Action::Menu, &["f10"]),
    (Action::DebugOverlay, &["ctrl+alt+shift+d"]),
    (Action::Duplicate, &["ctrl+alt+d"]),
    (Action::Trash, &["delete", "ctrl+d"]),
    (Action::Redo, &["ctrl+y"]),
    (Action::PathEditor, &["alt+d", "ctrl+l", "f4"]),
    (Action::Parent, &["alt+up"]),
    (Action::HistoryBack, &["alt+left", "backspace"]),
    (Action::Search, &["ctrl+e", "ctrl+f", "f3"]),
    (Action::ToggleSelection, &["ctrl+space"]),
    (Action::RefreshListing, &["f5"]),
    (Action::SwitchPane, &["f6"]),
];

const FINDER_OVERRIDES: &[(Action, &[&str])] = &[
    (Action::Quit, &["super+q"]),
    (Action::Menu, &["ctrl+f2"]),
    (Action::Copy, &["super+c"]),
    (Action::Cut, &["super+x"]),
    (Action::Paste, &["super+v"]),
    (Action::Duplicate, &["super+d"]),
    (Action::Trash, &["super+delete"]),
    (Action::DeleteForever, &["super+alt+delete"]),
    (Action::EmptyTrash, &["super+shift+delete", "super+alt+shift+delete"]),
    (Action::Rename, &["enter"]),
    (Action::Undo, &["super+z"]),
    (Action::Redo, &["super+shift+z"]),
    (Action::NewFile, &["super+n"]),
    (Action::NewFolder, &["super+shift+n"]),
    (Action::Parent, &["super+up"]),
    (Action::HistoryBack, &["super+["]),
    (Action::HistoryForward, &["super+]"]),
    (Action::Home, &["super+shift+h"]),
    (Action::PathEditor, &["super+shift+g"]),
    (Action::Open, &["super+down", "super+o"]),
    (Action::ToggleHidden, &["super+shift+."]),
    (Action::ToggleSidebar, &["super+alt+s", "ctrl+super+s"]),
    (Action::TogglePreview, &["space", "super+y", "super+shift+p"]),
    (Action::ToggleSelection, &["shift+space"]),
    (Action::SelectAll, &["super+a"]),
    (Action::SwitchView, &["super+1", "super+2", "super+3", "super+4"]),
    (Action::Properties, &["super+i"]),
    (Action::Search, &["super+f"]),
    (Action::RefreshListing, &["f5"]),
    (Action::NewTab, &["super+t"]),
    (Action::CloseTab, &["super+w"]),
];

const NAUTILUS_OVERRIDES: &[(Action, &[&str])] = &[
    (Action::Menu, &["f10"]),
    (Action::Open, &["enter", "ctrl+o", "alt+down"]),
    (Action::ToggleTerminal, &["ctrl+period"]),
    (Action::Duplicate, &[]),
    (Action::Properties, &["ctrl+i", "alt+enter"]),
    (Action::ToggleSelection, &["ctrl+space"]),
    (Action::PathEditor, &["ctrl+l", "/", "~"]),
    (Action::Search, &["ctrl+f", "ctrl+shift+f"]),
    (Action::ZoomIn, &["ctrl+plus"]),
    (Action::ZoomOut, &["ctrl+minus"]),
    (Action::SwitchView, &["ctrl+1", "ctrl+2"]),
    (Action::ToggleSidebar, &["f9"]),
    (Action::TogglePreview, &["space"]),
    (Action::NextTab, &["ctrl+pagedown"]),
    (Action::PreviousTab, &["ctrl+pageup"]),
];

const DOLPHIN_OVERRIDES: &[(Action, &[&str])] = &[
    (Action::Menu, &["f10"]),
    (Action::Copy, &["ctrl+c", "ctrl+insert"]),
    (Action::Paste, &["ctrl+v", "shift+insert"]),
    (Action::PathEditor, &["ctrl+l", "alt+d", "f6"]),
    (Action::Parent, &["alt+up"]),
    (Action::HistoryBack, &["alt+left", "backspace"]),
    (Action::Search, &["ctrl+f", "ctrl+i", "/"]),
    (Action::InvertSelection, &["ctrl+shift+a"]),
    (Action::ToggleHidden, &["ctrl+h", "alt+."]),
    (Action::RefreshListing, &["f5"]),
    (Action::TogglePreview, &["f12"]),
    (Action::ZoomIn, &["ctrl+plus", "ctrl+="]),
    (Action::ZoomOut, &["ctrl+minus", "ctrl+-"]),
    (Action::SwitchView, &["ctrl+1", "ctrl+2", "ctrl+3", "ctrl+4"]),
    (Action::ToggleSidebar, &["ctrl+p"]),
    (Action::Palette, &["ctrl+shift+p"]),
    (Action::CompressTo, &["ctrl+alt+a"]),
    (Action::CloseTab, &["ctrl+w", "ctrl+escape"]),
    (Action::NextTab, &["ctrl+pagedown", "ctrl+]", "ctrl+tab"]),
    (Action::PreviousTab, &["ctrl+pageup", "ctrl+[", "ctrl+shift+tab"]),
    (Action::ToggleDualPane, &["f3"]),
    (Action::SwitchPane, &["ctrl+f3"]),
    (Action::CopyToOtherPane, &["shift+f5"]),
    (Action::MoveToOtherPane, &["shift+f6"]),
    (Action::ToggleTerminal, &["f4", "shift+f4"]),
];

const THUNAR_OVERRIDES: &[(Action, &[&str])] = &[
    (Action::Menu, &["f10"]),
    (Action::Copy, &["ctrl+c", "ctrl+insert"]),
    (Action::Paste, &["ctrl+v", "shift+insert"]),
    (Action::Duplicate, &[]),
    (Action::Parent, &["alt+up"]),
    (Action::HistoryBack, &["alt+left", "backspace"]),
    (Action::PathEditor, &["ctrl+l", "alt+d"]),
    (Action::Open, &["enter", "ctrl+o"]),
    (Action::ToggleSidebar, &["ctrl+b", "ctrl+e", "f9"]),
    (Action::ZoomIn, &["ctrl+plus", "ctrl+="]),
    (Action::ZoomOut, &["ctrl+minus"]),
    (Action::SwitchView, &["ctrl+1", "ctrl+2", "ctrl+3"]),
    (Action::ToggleDualPane, &["f3"]),
    (Action::SwitchPane, &[]),
    (Action::TogglePreview, &["ctrl+alt+p"]),
    (Action::ToggleTerminal, &["f4"]),
    (Action::RefreshListing, &["ctrl+r", "f5"]),
    (Action::NextTab, &["ctrl+pagedown", "ctrl+tab"]),
    (Action::PreviousTab, &["ctrl+pageup", "ctrl+shift+tab"]),
];

const YAZI_OVERRIDES: &[(Action, &[&str])] = &[
    (Action::Quit, &["ctrl+q", "q"]),
    (Action::Help, &["f1", "~"]),
    (Action::Copy, &["y"]),
    (Action::Cut, &["x"]),
    (Action::Paste, &["p", "shift+p"]),
    (Action::Duplicate, &[]),
    (Action::Trash, &["delete", "d"]),
    (Action::DeleteForever, &["shift+delete", "shift+d"]),
    (Action::Rename, &["f2", "r"]),
    (Action::Redo, &["ctrl+y", "ctrl+shift+z"]),
    (Action::NewFile, &["ctrl+n", "a"]),
    (Action::Parent, &["backspace", "h"]),
    (Action::HistoryBack, &["alt+left", "shift+h"]),
    (Action::HistoryForward, &["alt+right", "shift+l"]),
    (Action::Open, &["enter", "l", "o"]),
    (Action::OpenWith, &["ctrl+shift+o", "shift+o"]),
    (Action::MoveUp, &["up", "k"]),
    (Action::MoveDown, &["down", "j"]),
    (Action::MoveLast, &["end", "shift+g"]),
    (Action::PageUp, &["pageup", "ctrl+b", "ctrl+u"]),
    (Action::PageDown, &["pagedown", "ctrl+f", "ctrl+d"]),
    (Action::CloseTab, &["ctrl+w", "ctrl+c"]),
    (Action::NextTab, &["ctrl+tab", "]"]),
    (Action::PreviousTab, &["ctrl+shift+tab", "["]),
    (Action::Search, &["s", "/", "f"]),
    (Action::ToggleHidden, &["ctrl+h", "."]),
    (Action::ToggleSelection, &["space"]),
    (Action::InvertSelection, &["ctrl+r"]),
    (Action::ToggleSidebar, &["ctrl+shift+b"]),
    (Action::TogglePreview, &["alt+p", "f9"]),
    (Action::ToggleTerminal, &["ctrl+`", "f4"]),
    (Action::CopyToOtherPane, &["ctrl+alt+c", "f5"]),
    (Action::MoveToOtherPane, &["ctrl+alt+m", "f6"]),
    (Action::RefreshListing, &[]),
    (Action::ReloadPlaces, &[]),
];

/// The canonical display form of one single-stroke shortcut string.
///
/// The parser installs the same aliases the binding layer uses
/// (`enter`/`return`, `esc`/`escape`, `pgdown`/`pagedown`,
/// `pgup`/`pageup`, and punctuation tokens), so comparing canonical forms
/// keeps conflict detection from missing two bindings on the same physical
/// key. Text that does not expand to exactly one sequence of exactly one part
/// has no canonical form; a comma list and a multi-stroke chord answer `None`.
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

    /// Build the Windows File Explorer preset table.
    #[must_use]
    pub fn explorer() -> Self {
        Self::overridden(EXPLORER_OVERRIDES)
    }

    /// Build the macOS Finder preset table.
    #[must_use]
    pub fn finder() -> Self {
        Self::overridden(FINDER_OVERRIDES)
    }

    /// Build the GNOME Files preset table.
    #[must_use]
    pub fn nautilus() -> Self {
        Self::overridden(NAUTILUS_OVERRIDES)
    }

    /// Build the KDE Dolphin preset table.
    #[must_use]
    pub fn dolphin() -> Self {
        Self::overridden(DOLPHIN_OVERRIDES)
    }

    /// Build the XFCE Thunar preset table.
    #[must_use]
    pub fn thunar() -> Self {
        Self::overridden(THUNAR_OVERRIDES)
    }

    /// Build the Yazi preset table.
    #[must_use]
    pub fn yazi() -> Self {
        Self::overridden(YAZI_OVERRIDES)
    }

    fn overridden(overrides: &[(Action, &[&str])]) -> Self {
        let mut table = Self::defaults();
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

    fn assert_bindings(preset: KeymapPreset, expected: &[(Action, &[&str])]) {
        let table = preset.bindings();
        for (action, shortcuts) in expected {
            assert_eq!(table.get(*action), *shortcuts, "{preset:?} {action:?}");
        }
    }

    #[test]
    fn the_tfm_preset_uses_the_documented_defaults() {
        let table = KeymapPreset::Tfm.bindings();
        assert_eq!(table.get(Action::Quit), ["ctrl+q"]);
        assert_eq!(table.get(Action::Copy), ["ctrl+c"]);
        assert_eq!(table.get(Action::Palette), ["ctrl+p", "ctrl+shift+p"]);
        assert_eq!(table.get(Action::Redo), ["ctrl+shift+z"]);
        assert_eq!(table.get(Action::NewFile), ["ctrl+n"]);
        assert_eq!(table.get(Action::OpenWith), ["ctrl+shift+o"]);
        assert_eq!(table.get(Action::Run), ["ctrl+enter"]);
        assert_eq!(table.get(Action::RunInTerminal), ["ctrl+shift+enter"]);
        assert_eq!(table.get(Action::Parent), ["backspace"]);
        assert_eq!(table.get(Action::InvertSelection), ["ctrl+shift+i"]);
        assert_eq!(table.get(Action::ReloadPlaces), ["ctrl+shift+r"]);
        assert_eq!(table.get(Action::TogglePreview), ["alt+p"]);
        assert_eq!(table.get(Action::RefreshListing), ["f5", "ctrl+r"]);
        assert_eq!(table.get(Action::Sort), ["ctrl+shift+s"]);
        assert_eq!(table.get(Action::ReverseSort), ["ctrl+alt+s"]);
        assert_eq!(table.get(Action::Search), ["ctrl+f"]);
        assert_eq!(table.get(Action::SwitchPane), ["ctrl+alt+tab"]);
        assert_eq!(table.get(Action::CopyToOtherPane), ["ctrl+alt+c"]);
        assert_eq!(table.get(Action::MoveToOtherPane), ["ctrl+alt+m"]);
        assert_eq!(table.get(Action::OpenInOtherPane), ["ctrl+alt+enter"]);
        assert_eq!(table.get(Action::ToggleTerminal), ["ctrl+`"]);
        assert_eq!(table.get(Action::ExtractHere), ["ctrl+shift+e"]);
        assert_eq!(table.get(Action::CompressTo), ["ctrl+shift+a"]);
        assert_eq!(table.get(Action::DebugOverlay), ["ctrl+alt+d"]);
        for action in [Action::EmptyTrash, Action::Restore, Action::Eject, Action::Mount, Action::Disconnect] {
            assert_eq!(table.get(action).len(), 0, "{action:?} stays unbound");
        }
        let f_keys: Vec<String> = table
            .entries()
            .flat_map(|(_, shortcuts)| shortcuts.iter().cloned())
            .filter(|shortcut| shortcut.starts_with('f'))
            .collect();
        assert_eq!(f_keys, ["f1", "f2", "f5"], "only F1, F2, and F5 stay in the default");
    }

    #[test]
    fn the_yazi_preset_uses_its_keys_and_list_view() {
        let table = KeymapPreset::Yazi.bindings();
        assert_eq!(table.get(Action::Quit), ["ctrl+q", "q"]);
        assert_eq!(table.get(Action::MoveDown), ["down", "j"]);
        assert_eq!(KeymapPreset::Yazi.browser_view(), BrowserView::List);
        assert!(KeymapPreset::Yazi.disables_type_to_search());
        assert_eq!(table.get(Action::Search), ["s", "/", "f"]);
        assert_eq!(table.get(Action::ToggleSelection), ["space"]);
        assert_eq!(table.get(Action::Console), ["ctrl+shift+l"], "the console keeps its default in the yazi preset");
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one table checks every desktop preset's native keys together")]
    fn desktop_presets_use_their_native_keys() {
        let _ = BindingTable::explorer();
        let _ = BindingTable::finder();
        let _ = BindingTable::nautilus();
        let _ = BindingTable::dolphin();
        let _ = BindingTable::thunar();
        assert_eq!(KeymapPreset::Explorer.browser_view(), BrowserView::Grid);
        assert_eq!(KeymapPreset::Finder.browser_view(), BrowserView::Grid);
        assert_eq!(KeymapPreset::Nautilus.browser_view(), BrowserView::Grid);
        assert_eq!(KeymapPreset::Dolphin.browser_view(), BrowserView::Grid);
        assert_eq!(KeymapPreset::Thunar.browser_view(), BrowserView::Grid);

        assert_bindings(
            KeymapPreset::Explorer,
            &[
                (Action::Menu, &["f10"]),
                (Action::Trash, &["delete", "ctrl+d"]),
                (Action::Duplicate, &["ctrl+alt+d"]),
                (Action::DebugOverlay, &["ctrl+alt+shift+d"]),
                (Action::Search, &["ctrl+e", "ctrl+f", "f3"]),
                (Action::PathEditor, &["alt+d", "ctrl+l", "f4"]),
                (Action::RefreshListing, &["f5"]),
                (Action::Redo, &["ctrl+y"]),
                (Action::SwitchPane, &["f6"]),
                (Action::HistoryBack, &["alt+left", "backspace"]),
                (Action::ToggleSelection, &["ctrl+space"]),
                (Action::ToggleTerminal, &["ctrl+`"]),
                (Action::TogglePreview, &["alt+p"]),
            ],
        );
        assert_bindings(
            KeymapPreset::Finder,
            &[
                (Action::Quit, &["super+q"]),
                (Action::Menu, &["ctrl+f2"]),
                (Action::Copy, &["super+c"]),
                (Action::Cut, &["super+x"]),
                (Action::Paste, &["super+v"]),
                (Action::Duplicate, &["super+d"]),
                (Action::Trash, &["super+delete"]),
                (Action::DeleteForever, &["super+alt+delete"]),
                (Action::EmptyTrash, &["super+shift+delete", "super+alt+shift+delete"]),
                (Action::Rename, &["enter"]),
                (Action::Undo, &["super+z"]),
                (Action::Redo, &["super+shift+z"]),
                (Action::NewFile, &["super+n"]),
                (Action::NewFolder, &["super+shift+n"]),
                (Action::Parent, &["super+up"]),
                (Action::HistoryBack, &["super+["]),
                (Action::HistoryForward, &["super+]"]),
                (Action::Home, &["super+shift+h"]),
                (Action::PathEditor, &["super+shift+g"]),
                (Action::Open, &["super+down", "super+o"]),
                (Action::ToggleHidden, &["super+shift+."]),
                (Action::ToggleSidebar, &["super+alt+s", "ctrl+super+s"]),
                (Action::TogglePreview, &["space", "super+y", "super+shift+p"]),
                (Action::ToggleSelection, &["shift+space"]),
                (Action::SelectAll, &["super+a"]),
                (Action::SwitchView, &["super+1", "super+2", "super+3", "super+4"]),
                (Action::Properties, &["super+i"]),
                (Action::Search, &["super+f"]),
                (Action::RefreshListing, &["f5"]),
                (Action::NewTab, &["super+t"]),
                (Action::CloseTab, &["super+w"]),
                (Action::NextTab, &["ctrl+tab"]),
                (Action::PreviousTab, &["ctrl+shift+tab"]),
                (Action::ZoomIn, &["ctrl+="]),
                (Action::ZoomOut, &["ctrl+-"]),
            ],
        );
        assert_bindings(
            KeymapPreset::Nautilus,
            &[
                (Action::Menu, &["f10"]),
                (Action::Quit, &["ctrl+q"]),
                (Action::Help, &["f1"]),
                (Action::Open, &["enter", "ctrl+o", "alt+down"]),
                (Action::ToggleTerminal, &["ctrl+period"]),
                (Action::Duplicate, &[]),
                (Action::Properties, &["ctrl+i", "alt+enter"]),
                (Action::ToggleSelection, &["ctrl+space"]),
                (Action::PathEditor, &["ctrl+l", "/", "~"]),
                (Action::Search, &["ctrl+f", "ctrl+shift+f"]),
                (Action::ZoomIn, &["ctrl+plus"]),
                (Action::ZoomOut, &["ctrl+minus"]),
                (Action::SwitchView, &["ctrl+1", "ctrl+2"]),
                (Action::RefreshListing, &["f5", "ctrl+r"]),
                (Action::ToggleSidebar, &["f9"]),
                (Action::TogglePreview, &["space"]),
                (Action::NextTab, &["ctrl+pagedown"]),
                (Action::PreviousTab, &["ctrl+pageup"]),
                (Action::ToggleDualPane, &["ctrl+shift+d"]),
            ],
        );
        assert_bindings(
            KeymapPreset::Dolphin,
            &[
                (Action::Menu, &["f10"]),
                (Action::Copy, &["ctrl+c", "ctrl+insert"]),
                (Action::Cut, &["ctrl+x"]),
                (Action::Paste, &["ctrl+v", "shift+insert"]),
                (Action::Duplicate, &["ctrl+d"]),
                (Action::PathEditor, &["ctrl+l", "alt+d", "f6"]),
                (Action::HistoryBack, &["alt+left", "backspace"]),
                (Action::Search, &["ctrl+f", "ctrl+i", "/"]),
                (Action::InvertSelection, &["ctrl+shift+a"]),
                (Action::ToggleHidden, &["ctrl+h", "alt+."]),
                (Action::RefreshListing, &["f5"]),
                (Action::TogglePreview, &["f12"]),
                (Action::ZoomIn, &["ctrl+plus", "ctrl+="]),
                (Action::ZoomOut, &["ctrl+minus", "ctrl+-"]),
                (Action::SwitchView, &["ctrl+1", "ctrl+2", "ctrl+3", "ctrl+4"]),
                (Action::ToggleSidebar, &["ctrl+p"]),
                (Action::Palette, &["ctrl+shift+p"]),
                (Action::CompressTo, &["ctrl+alt+a"]),
                (Action::CloseTab, &["ctrl+w", "ctrl+escape"]),
                (Action::NextTab, &["ctrl+pagedown", "ctrl+]", "ctrl+tab"]),
                (Action::PreviousTab, &["ctrl+pageup", "ctrl+[", "ctrl+shift+tab"]),
                (Action::ToggleDualPane, &["f3"]),
                (Action::SwitchPane, &["ctrl+f3"]),
                (Action::CopyToOtherPane, &["shift+f5"]),
                (Action::MoveToOtherPane, &["shift+f6"]),
                (Action::ToggleTerminal, &["f4", "shift+f4"]),
                (Action::RunInTerminal, &["ctrl+shift+enter"]),
            ],
        );
        assert_bindings(
            KeymapPreset::Thunar,
            &[
                (Action::Menu, &["f10"]),
                (Action::Copy, &["ctrl+c", "ctrl+insert"]),
                (Action::Paste, &["ctrl+v", "shift+insert"]),
                (Action::Duplicate, &[]),
                (Action::HistoryBack, &["alt+left", "backspace"]),
                (Action::PathEditor, &["ctrl+l", "alt+d"]),
                (Action::Open, &["enter", "ctrl+o"]),
                (Action::ToggleSidebar, &["ctrl+b", "ctrl+e", "f9"]),
                (Action::ZoomIn, &["ctrl+plus", "ctrl+="]),
                (Action::ZoomOut, &["ctrl+minus"]),
                (Action::SwitchView, &["ctrl+1", "ctrl+2", "ctrl+3"]),
                (Action::ToggleDualPane, &["f3"]),
                (Action::SwitchPane, &[]),
                (Action::TogglePreview, &["ctrl+alt+p"]),
                (Action::ToggleTerminal, &["f4"]),
                (Action::RefreshListing, &["ctrl+r", "f5"]),
                (Action::NextTab, &["ctrl+pagedown", "ctrl+tab"]),
                (Action::PreviousTab, &["ctrl+pageup", "ctrl+shift+tab"]),
                (Action::EmptyTrash, &[]),
            ],
        );
    }

    #[test]
    fn preset_names_labels_and_views_round_trip() {
        assert_eq!(KeymapPreset::default(), KeymapPreset::Tfm);
        for preset in KeymapPreset::ALL {
            assert_eq!(KeymapPreset::parse(preset.as_str()), Some(preset));
            assert_ne!(preset.label(), "");
            assert_eq!(preset.default_preferences().view, preset.browser_view());
        }
        assert_eq!(KeymapPreset::parse("unknown"), None);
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
        for preset in KeymapPreset::ALL {
            assert!(preset.bindings().conflicts().is_empty(), "{preset:?}: {:?}", preset.bindings().conflicts());
        }
    }

    #[test]
    fn no_preset_binds_one_canonical_shortcut_to_two_actions() {
        for preset in KeymapPreset::ALL {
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
        assert_eq!(table.get(Action::Quit), ["ctrl+q", "q"]);
        assert_eq!(table.get(Action::Copy), ["y"]);
        assert_eq!(table.get(Action::Cut), ["x"]);
        assert_eq!(table.get(Action::Paste), ["p", "shift+p"]);
        assert_eq!(table.get(Action::Rename), ["f2", "r"]);
        assert_eq!(table.get(Action::Trash), ["delete", "d"]);
        assert_eq!(table.get(Action::MoveUp), ["up", "k"]);
        assert_eq!(table.get(Action::MoveDown), ["down", "j"]);
        assert_eq!(table.get(Action::MoveLast), ["end", "shift+g"]);
        assert_eq!(table.get(Action::Open), ["enter", "l", "o"]);
        assert_eq!(table.get(Action::Parent), ["backspace", "h"]);
        assert_eq!(table.get(Action::HistoryBack), ["alt+left", "shift+h"]);
        assert_eq!(table.get(Action::HistoryForward), ["alt+right", "shift+l"]);
        assert_eq!(table.get(Action::ToggleHidden), ["ctrl+h", "."]);
        assert_eq!(table.get(Action::PageUp), ["pageup", "ctrl+b", "ctrl+u"]);
        assert_eq!(table.get(Action::PageDown), ["pagedown", "ctrl+f", "ctrl+d"]);
        assert_eq!(table.get(Action::Search), ["s", "/", "f"]);
        assert_eq!(table.get(Action::ToggleSelection), ["space"]);
        assert_eq!(table.get(Action::InvertSelection), ["ctrl+r"]);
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
        for preset in KeymapPreset::ALL {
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
        assert_eq!(super::canonical_shortcut("ctrl+plus").as_deref(), Some("ctrl++"));
        assert_eq!(super::canonical_shortcut("ctrl+minus").as_deref(), Some("ctrl+-"));
        assert_eq!(super::canonical_shortcut("ctrl+period").as_deref(), Some("ctrl+."));
        assert_eq!(super::canonical_shortcut("shift+del").as_deref(), Some("shift+delete"));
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
