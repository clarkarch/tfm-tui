//! The framework adapter that owns the `OpenTUI` keymap engine.

use super::presets::BindingTable;
use crate::shell::runtime::RuntimeEvent;
use opentui::keymap::{Binding, Command, KeyResult, Keymap, Layer};
use opentui::prelude::{AppProxy, KeyEvent};

/// A live keymap built from a validated binding table.
#[derive(Clone)]
pub(crate) struct KeyBindings {
    keymap: Keymap<()>,
}

impl KeyBindings {
    /// Build the engine layers and register one command per action.
    #[must_use]
    pub(crate) fn new(proxy: &AppProxy, table: &BindingTable) -> Self {
        let keymap = Keymap::<()>::new();
        let mut commands = Vec::new();
        let mut bindings = Vec::new();

        for (action, shortcuts) in table.entries() {
            let name = action.command_name().to_owned();
            let action_proxy = proxy.clone();
            commands.push(Command::new(name.clone(), move |_| {
                let _ = action_proxy.send(RuntimeEvent::Action(action));
            }));
            for shortcut in shortcuts {
                bindings.push(Binding::new(shortcut.as_str()).cmd(name.clone()));
            }
        }

        let layer = Layer::new().commands(commands).bindings(bindings);
        keymap.register_layer(layer).forget();
        Self { keymap }
    }

    /// Register a higher-priority layer so live remaps take effect.
    pub(crate) fn reload(&self, proxy: &AppProxy, table: &BindingTable) {
        let mut commands = Vec::new();
        let mut bindings = Vec::new();
        for (action, shortcuts) in table.entries() {
            let name = action.command_name().to_owned();
            let action_proxy = proxy.clone();
            commands.push(Command::new(name.clone(), move |_| {
                let _ = action_proxy.send(RuntimeEvent::Action(action));
            }));
            for shortcut in shortcuts {
                bindings.push(Binding::new(shortcut.as_str()).cmd(name.clone()));
            }
        }
        let layer = Layer::new().priority(100).commands(commands).bindings(bindings);
        self.keymap.register_layer(layer).forget();
    }

    /// Resolve one key press.
    #[must_use]
    pub(crate) fn handle(&self, key: &KeyEvent) -> KeyResult {
        self.keymap.handle_key(key)
    }
}
