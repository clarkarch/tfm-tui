//! The framework adapter that owns the `OpenTUI` keymap engine.
//!
//! ## States
//!
//! The adapter owns one engine and one registered layer. The layer's
//! [`Disposer`] is the ownership token: dropping it unregisters the layer.
//!
//! ## Events
//!
//! `new` installs the binding expanders and registers the initial layer.
//! `reload` drops the old layer and registers a replacement, so live remaps
//! and unbinds take effect without stacking layers or falling through to
//! stale bindings.
//!
//! ## Invariants
//!
//! - Exactly one binding layer is registered at any time.
//! - The comma and alias expanders are installed before the first layer and
//!   stay installed for the life of the adapter, so `enter` reaches `return`
//!   and a comma list binds every listed key.
//! - An action with an empty shortcut list has no binding anywhere.
//! - A shortcut that the engine cannot parse binds nothing; `new` and
//!   `reload` return one [`BindingError`] for it instead of dropping it.
//! - The engine handle is shared with the input closure by cloning `Keymap`
//!   (which holds an `Rc` internally); replacing the layer updates every
//!   handle.

use super::action::Action;
use super::presets::{BindingTable, KEY_ALIASES};
use crate::shell::runtime::RuntimeEvent;
use opentui::keymap::{Binding, Command, Disposer, Keymap, Layer, addons};
use opentui::prelude::AppProxy;

/// One shortcut that failed to parse while its layer was registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BindingError {
    action: Action,
    message: String,
}

impl BindingError {
    /// The action whose shortcut failed.
    pub(crate) const fn action(&self) -> Action {
        self.action
    }

    /// The engine's parse error.
    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

/// A live keymap built from a validated binding table.
pub(crate) struct KeyBindings {
    keymap: Keymap<()>,
    layer: Disposer,
    // The expanders deregister on drop, so they must outlive the layers that
    // rely on them.
    _expanders: [Disposer; 2],
}

impl KeyBindings {
    /// Build the engine and register one command per action.
    ///
    /// Returns every shortcut that failed to parse. The command still
    /// registers, so a partially valid action keeps its working keys.
    #[must_use]
    pub(crate) fn new(proxy: &AppProxy, table: &BindingTable) -> (Self, Vec<BindingError>) {
        let keymap = Keymap::<()>::new();
        let expanders = [addons::comma_bindings(&keymap), addons::key_aliases(&keymap, KEY_ALIASES)];
        let (layer, errors) = register_layer(&keymap, proxy, table);
        (Self { keymap, layer, _expanders: expanders }, errors)
    }

    /// Replace the registered layer so live remaps and unbinds take effect.
    ///
    /// Returns every shortcut that failed to parse.
    pub(crate) fn reload(&mut self, proxy: &AppProxy, table: &BindingTable) -> Vec<BindingError> {
        // Drop the old layer first: a surviving lower layer would keep old
        // bindings alive and let unbound actions fall through.
        self.layer = Disposer::noop();
        let (layer, errors) = register_layer(&self.keymap, proxy, table);
        self.layer = layer;
        errors
    }

    /// The shared engine handle for the input closure.
    pub(crate) fn keymap(&self) -> Keymap<()> {
        self.keymap.clone()
    }
}

fn register_layer(keymap: &Keymap<()>, proxy: &AppProxy, table: &BindingTable) -> (Disposer, Vec<BindingError>) {
    let mut commands = Vec::new();
    let mut bindings = Vec::new();
    let mut errors = Vec::new();
    for (action, shortcuts) in table.entries() {
        let name = action.command_name().to_owned();
        let action_proxy = proxy.clone();
        commands.push(Command::new(name.clone(), move |_| {
            let _ = action_proxy.send(RuntimeEvent::Action(action));
        }));
        for shortcut in shortcuts {
            // Validation and binding pass the same text through the same
            // engine expanders. One shortcut is one `Binding`, even when a
            // comma list expands it into several keys.
            match keymap.parse_binding(shortcut.as_str()) {
                Err(message) => errors.push(BindingError { action, message }),
                Ok(expanded) if !expanded.is_empty() => {
                    // One key runs one command: the first matching binding in
                    // registration order wins, so a duplicate never runs twice.
                    bindings.push(Binding::new(shortcut.as_str()).cmd(name.clone()).fallthrough(false));
                }
                Ok(_) => {}
            }
        }
    }
    let layer = Layer::new().commands(commands).bindings(bindings);
    (keymap.register_layer(layer), errors)
}

#[cfg(test)]
mod tests {
    use super::KeyBindings;
    use crate::keys::action::Action;
    use crate::keys::presets::{BindingTable, KeymapPreset};
    use opentui::input::{KeyCode, KeyEvent, Modifiers};
    use opentui::testing::TestApp;

    fn ctrl_q() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('q'), Modifiers::CTRL)
    }

    /// The press a shortcut names, translating the alias and punctuation
    /// spellings that `Shortcut::parse` does not know.
    fn press(shortcut: &str) -> KeyEvent {
        let translated: String = shortcut
            .split('+')
            .map(|part| {
                let lower = part.to_ascii_lowercase();
                match lower.as_str() {
                    "esc" => "escape",
                    "pgdown" => "pagedown",
                    "pgup" => "pageup",
                    "enter" => "return",
                    "plus" => "+",
                    "minus" => "-",
                    "period" => ".",
                    "comma" => ",",
                    "slash" => "/",
                    "backslash" => "\\",
                    "semicolon" => ";",
                    "quote" => "'",
                    "backquote" => "`",
                    "leftbracket" => "[",
                    "rightbracket" => "]",
                    "equal" => "=",
                    "lt" => "<",
                    "gt" => ">",
                    other => other,
                }
                .to_owned()
            })
            .collect::<Vec<_>>()
            .join("+");
        let mut event = KeyEvent::from_shortcut(&translated)
            .unwrap_or_else(|| panic!("{shortcut:?} should parse as {translated:?}"));
        if shortcut.split('+').any(|part| part.eq_ignore_ascii_case("shift")) {
            event.modifiers |= Modifiers::SHIFT;
        }
        event
    }

    fn table_for(action: Action, shortcuts: &[&str]) -> BindingTable {
        let mut table = BindingTable::defaults();
        table.set(action, shortcuts.iter().map(|shortcut| (*shortcut).to_owned()).collect());
        table
    }

    #[test]
    fn only_the_first_action_on_one_stroke_fires() {
        use crate::shell::runtime::RuntimeEvent;
        use std::sync::{Arc, Mutex};

        let app = TestApp::new(20, 5);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::Action(action) = event
                && let Ok(mut seen) = sink.lock()
            {
                seen.push(*action);
            }
        });
        let mut table = BindingTable::defaults();
        table.set(Action::MoveDown, vec!["x".to_owned()]);
        table.set(Action::Copy, vec!["x".to_owned()]);
        let expected = table
            .entries()
            .find(|(_, shortcuts)| shortcuts.iter().any(|shortcut| shortcut == "x"))
            .map(|(action, _)| action)
            .expect("one action owns the shared key");
        let (bindings, errors) = KeyBindings::new(&app.proxy(), &table);
        assert_eq!(errors.len(), 0);

        assert!(bindings.keymap().handle_key(&press("x")).prevent_default);
        assert!(
            app.wait_until(std::time::Duration::from_secs(1), || { seen.lock().is_ok_and(|seen| seen.len() == 1) }),
            "only the first duplicate binding runs"
        );
        let actions = seen.lock().expect("seen").clone();
        assert_eq!(actions, [expected], "the registration order decides the winner");
    }

    #[test]
    fn a_bound_key_resolves_to_its_action() {
        let app = TestApp::new(20, 5);
        let (bindings, errors) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let result = bindings.keymap().handle_key(&ctrl_q());

        assert!(result.prevent_default, "ctrl+q should be consumed by the binding");
        assert_eq!(errors.len(), 0, "the presets should parse without errors");
    }

    #[test]
    fn every_preset_shortcut_binds_and_fires() {
        for preset in KeymapPreset::ALL {
            let app = TestApp::new(20, 5);
            let table = preset.bindings();
            let (bindings, errors) = KeyBindings::new(&app.proxy(), &table);
            assert_eq!(errors.len(), 0, "{preset:?} should parse without errors");
            for (action, shortcuts) in table.entries() {
                for shortcut in shortcuts {
                    let event = press(shortcut);
                    assert!(
                        bindings.keymap().handle_key(&event).prevent_default,
                        "{action:?} binding {shortcut:?} should fire"
                    );
                }
            }
        }
    }

    #[test]
    fn tricky_preset_keys_match_terminal_events() {
        let cases = [
            ("ctrl+plus", KeyEvent::new(KeyCode::Char('+'), Modifiers::CTRL)),
            ("ctrl+minus", KeyEvent::new(KeyCode::Char('-'), Modifiers::CTRL)),
            ("ctrl+period", KeyEvent::new(KeyCode::Char('.'), Modifiers::CTRL)),
            ("/", KeyEvent::new(KeyCode::Char('/'), Modifiers::NONE)),
            ("~", KeyEvent::new(KeyCode::Char('~'), Modifiers::NONE)),
            ("alt+.", KeyEvent::new(KeyCode::Char('.'), Modifiers::ALT)),
            ("ctrl+]", KeyEvent::new(KeyCode::Char(']'), Modifiers::CTRL)),
            ("ctrl+[", KeyEvent::new(KeyCode::Char('['), Modifiers::CTRL)),
            ("shift+delete", KeyEvent::new(KeyCode::Delete, Modifiers::SHIFT)),
            ("shift+del", KeyEvent::new(KeyCode::Delete, Modifiers::SHIFT)),
            ("shift+insert", KeyEvent::new(KeyCode::Insert, Modifiers::SHIFT)),
        ];
        for (shortcut, event) in cases {
            let app = TestApp::new(20, 5);
            let (bindings, errors) = KeyBindings::new(&app.proxy(), &table_for(Action::Quit, &[shortcut]));
            assert_eq!(errors.len(), 0, "{shortcut:?} should parse");
            assert!(
                bindings.keymap().handle_key(&event).prevent_default,
                "{shortcut:?} should match the terminal event {event:?}"
            );
        }
    }

    #[test]
    fn enter_alias_esc_alias_alt_enter_and_ctrl_alt_page_down_bind() {
        for shortcut in ["enter", "esc", "alt+enter", "ctrl+alt+pgdown"] {
            let app = TestApp::new(20, 5);
            let (bindings, errors) = KeyBindings::new(&app.proxy(), &table_for(Action::Quit, &[shortcut]));
            assert_eq!(errors.len(), 0, "{shortcut:?} should parse");
            let event = press(shortcut);
            assert!(bindings.keymap().handle_key(&event).prevent_default, "{shortcut:?} should fire");
        }
    }

    #[test]
    fn a_comma_list_binds_every_listed_key_with_one_binding() {
        let app = TestApp::new(20, 5);
        let (bindings, errors) = KeyBindings::new(&app.proxy(), &table_for(Action::Quit, &["ctrl+a,ctrl+b"]));
        assert_eq!(errors.len(), 0);

        assert!(bindings.keymap().handle_key(&press("ctrl+a")).prevent_default);
        assert!(bindings.keymap().handle_key(&press("ctrl+b")).prevent_default);
    }

    #[test]
    fn a_captured_key_must_parse_as_one_stroke_of_text() {
        let app = TestApp::new(20, 5);
        let (bindings, _) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        // A Kitty functional key name is one stroke, and its text parses.
        assert!(bindings.keymap().parse_key("kpenter").is_ok());
        // The first-class path only knows `key<number>`, which is nine letters
        // as text, so a capture must parse text rather than a Stroke.
        assert!(bindings.keymap().parse_key("key57441").is_err());
    }

    #[test]
    fn an_invalid_shortcut_reports_an_error_and_binds_nothing() {
        let app = TestApp::new(20, 5);
        let mut table = BindingTable::defaults();
        table.set(Action::Quit, vec!["ctrl+".to_owned()]);
        let (bindings, errors) = KeyBindings::new(&app.proxy(), &table);

        assert_eq!(errors.len(), 1);
        let error = errors.first().expect("one error");
        assert_eq!(error.action(), Action::Quit);
        assert_ne!(error.message(), "");
        assert!(!bindings.keymap().handle_key(&press("ctrl+q")).prevent_default);
    }

    #[test]
    fn an_unbound_key_is_not_consumed() {
        let app = TestApp::new(20, 5);
        let (bindings, _) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let result = bindings.keymap().handle_key(&KeyEvent::new(KeyCode::Char('z'), Modifiers::CTRL | Modifiers::ALT));

        assert!(!result.prevent_default);
    }

    #[test]
    fn reload_replaces_the_layer_so_unbinds_do_not_fall_through() {
        let app = TestApp::new(20, 5);
        let (mut bindings, _) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());
        assert!(bindings.keymap().handle_key(&ctrl_q()).prevent_default);

        let table = table_for(Action::Quit, &[]);
        let errors = bindings.reload(&app.proxy(), &table);

        assert_eq!(errors.len(), 0);
        assert!(!bindings.keymap().handle_key(&ctrl_q()).prevent_default, "the old layer must not keep ctrl+q alive");
    }

    #[test]
    fn reload_applies_a_remap_without_keeping_the_old_key() {
        let app = TestApp::new(20, 5);
        let (mut bindings, _) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let table = table_for(Action::Quit, &["ctrl+x"]);
        let errors = bindings.reload(&app.proxy(), &table);

        assert_eq!(errors.len(), 0);
        assert!(!bindings.keymap().handle_key(&ctrl_q()).prevent_default);
        assert!(bindings.keymap().handle_key(&KeyEvent::new(KeyCode::Char('x'), Modifiers::CTRL)).prevent_default);
    }

    #[test]
    fn reload_reports_a_newly_invalid_shortcut() {
        let app = TestApp::new(20, 5);
        let (mut bindings, _) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let errors = bindings.reload(&app.proxy(), &table_for(Action::Quit, &["ctrl+"]));

        assert_eq!(errors.len(), 1);
        assert_eq!(errors.first().map(super::BindingError::action), Some(Action::Quit));
    }

    #[test]
    fn a_shared_handle_sees_the_replaced_layer() {
        let app = TestApp::new(20, 5);
        let (mut bindings, _) = KeyBindings::new(&app.proxy(), &BindingTable::defaults());
        let shared = bindings.keymap();

        bindings.reload(&app.proxy(), &table_for(Action::Quit, &[]));

        assert!(!shared.handle_key(&ctrl_q()).prevent_default);
    }
}
