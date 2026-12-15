//! The shipped `open` submenu.
//!
//! Kept apart from the document model so the default action list can grow
//! without growing the model file.

use super::{BuiltinCommand, DEFAULT_SUBMENU_ID, MenuEntry, MenuSurface, Submenu};

/// The built-in `Open` submenu.
#[must_use]
pub fn default_submenus() -> Vec<Submenu> {
    let mut open = Submenu::new(DEFAULT_SUBMENU_ID.to_owned(), BuiltinCommand::Open.label().to_owned());
    BuiltinCommand::Open.icon().clone_into(&mut open.icon);
    open.surfaces = vec![MenuSurface::Files];
    open.action = Some(BuiltinCommand::Open);
    open.entries = vec![
        MenuEntry::builtin(BuiltinCommand::OpenWithDefault),
        MenuEntry::builtin(BuiltinCommand::OpenInNewTab),
        MenuEntry::builtin(BuiltinCommand::OpenInNewPane),
        MenuEntry::builtin(BuiltinCommand::OpenTerminalHere),
        MenuEntry::builtin(BuiltinCommand::Preview),
        MenuEntry::builtin(BuiltinCommand::OpenInTerminal),
        MenuEntry::builtin(BuiltinCommand::RunInTerminal),
    ];
    vec![open]
}
