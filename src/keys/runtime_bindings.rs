//! The framework adapter that owns the `OpenTUI` keymap engine.
//!
//! ## States
//!
//! The adapter owns one engine and one registered layer. The layer's
//! [`Disposer`] is the ownership token: dropping it unregisters the layer.
//!
//! ## Events
//!
//! `new` registers the initial layer. `reload` drops the old layer and
//! registers a replacement, so live remaps and unbinds take effect without
//! stacking layers or falling through to stale bindings.
//!
//! ## Invariants
//!
//! - Exactly one binding layer is registered at any time.
//! - An action with an empty shortcut list has no binding anywhere.
//! - The engine handle is shared with the input closure as an `Rc` clone;
//!   replacing the layer updates every handle.

use super::presets::BindingTable;
use crate::shell::runtime::RuntimeEvent;
use opentui::keymap::{Binding, Command, Disposer, Key, Keymap, Layer, Stroke};
use opentui::prelude::{AppProxy, KeyEvent};

/// A live keymap built from a validated binding table.
pub(crate) struct KeyBindings {
    keymap: Keymap<()>,
    layer: Disposer,
}

impl KeyBindings {
    /// Build the engine and register one command per action.
    #[must_use]
    pub(crate) fn new(proxy: &AppProxy, table: &BindingTable) -> Self {
        let keymap = Keymap::<()>::new();
        let layer = register_layer(&keymap, proxy, table);
        Self { keymap, layer }
    }

    /// Replace the registered layer so live remaps and unbinds take effect.
    pub(crate) fn reload(&mut self, proxy: &AppProxy, table: &BindingTable) {
        // Drop the old layer first: a surviving lower layer would keep old
        // bindings alive and let unbound actions fall through.
        self.layer = Disposer::noop();
        self.layer = register_layer(&self.keymap, proxy, table);
    }

    /// The shared engine handle for the input closure.
    pub(crate) fn keymap(&self) -> Keymap<()> {
        self.keymap.clone()
    }
}

fn register_layer(keymap: &Keymap<()>, proxy: &AppProxy, table: &BindingTable) -> Disposer {
    let mut commands = Vec::new();
    let mut bindings = Vec::new();
    for (action, shortcuts) in table.entries() {
        let name = action.command_name().to_owned();
        let action_proxy = proxy.clone();
        commands.push(Command::new(name.clone(), move |_| {
            let _ = action_proxy.send(RuntimeEvent::Action(action));
        }));
        for shortcut in shortcuts {
            // Bind through the parsed stroke: the engine's token table names
            // Enter "return", so raw text like "enter" would silently drop.
            if let Some(event) = KeyEvent::from_shortcut(shortcut) {
                bindings.push(Binding::new(Key::Stroke(Stroke::from_event(&event))).cmd(name.clone()));
            }
        }
    }
    let layer = Layer::new().commands(commands).bindings(bindings);
    keymap.register_layer(layer)
}

#[cfg(test)]
mod tests {
    use super::KeyBindings;
    use crate::keys::action::Action;
    use crate::keys::presets::BindingTable;
    use opentui::input::{KeyCode, KeyEvent, Modifiers};
    use opentui::testing::TestApp;

    fn ctrl_q() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('q'), Modifiers::CTRL)
    }

    #[test]
    fn a_bound_key_resolves_to_its_action() {
        let app = TestApp::new(20, 5);
        let bindings = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let result = bindings.keymap().handle_key(&ctrl_q());

        assert!(result.prevent_default, "ctrl+q should be consumed by the binding");
    }

    #[test]
    fn an_unbound_key_is_not_consumed() {
        let app = TestApp::new(20, 5);
        let bindings = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let result =
            bindings.keymap().handle_key(&KeyEvent::new(KeyCode::Char('z'), Modifiers::CTRL | Modifiers::SHIFT));

        assert!(!result.prevent_default);
    }

    #[test]
    fn reload_replaces_the_layer_so_unbinds_do_not_fall_through() {
        let app = TestApp::new(20, 5);
        let mut bindings = KeyBindings::new(&app.proxy(), &BindingTable::defaults());
        assert!(bindings.keymap().handle_key(&ctrl_q()).prevent_default);

        let mut table = BindingTable::defaults();
        table.set(Action::Quit, Vec::new());
        bindings.reload(&app.proxy(), &table);

        assert!(!bindings.keymap().handle_key(&ctrl_q()).prevent_default, "the old layer must not keep ctrl+q alive");
    }

    #[test]
    fn reload_applies_a_remap_without_keeping_the_old_key() {
        let app = TestApp::new(20, 5);
        let mut bindings = KeyBindings::new(&app.proxy(), &BindingTable::defaults());

        let mut table = BindingTable::defaults();
        table.set(Action::Quit, vec!["ctrl+x".to_owned()]);
        bindings.reload(&app.proxy(), &table);

        assert!(!bindings.keymap().handle_key(&ctrl_q()).prevent_default);
        assert!(bindings.keymap().handle_key(&KeyEvent::new(KeyCode::Char('x'), Modifiers::CTRL)).prevent_default);
    }

    #[test]
    fn a_shared_handle_sees_the_replaced_layer() {
        let app = TestApp::new(20, 5);
        let mut bindings = KeyBindings::new(&app.proxy(), &BindingTable::defaults());
        let shared = bindings.keymap();

        let mut table = BindingTable::defaults();
        table.set(Action::Quit, Vec::new());
        bindings.reload(&app.proxy(), &table);

        assert!(!shared.handle_key(&ctrl_q()).prevent_default);
    }
}
