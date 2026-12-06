//! Context-menu pointer events, cursor moves, and filter keys.

use super::super::ShellRuntime;
use crate::shell::context_menu::{MenuArea, Move};
use crate::shell::state::ShellEvent;
use opentui::prelude::{Cx, Modifiers};

pub(crate) fn click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: usize, column: u16, row: u16) {
    runtime.handle_context_click(cx, index, column, row);
}

pub(crate) fn empty_click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.handle_context_empty(cx, column, row);
}

pub(crate) fn place_click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: usize, column: u16, row: u16) {
    runtime.handle_context_place(cx, index, column, row);
}

pub(crate) fn close(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    for effect in runtime.state.transition(ShellEvent::CloseContextMenu) {
        runtime.apply_effect(cx.app(), effect);
    }
}

pub(crate) fn retarget(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.handle_context_retarget(cx, column, row);
}

pub(crate) fn passthrough(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16, modifiers: Modifiers) {
    runtime.handle_context_passthrough(cx, column, row, modifiers);
}

pub(crate) fn menu_move(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, direction: Move) {
    runtime.context_state(cx, ShellEvent::MoveContext(direction));
}

pub(crate) fn menu_hover(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, area: MenuArea, index: Option<usize>) {
    runtime.context_state(cx, ShellEvent::HoverContext { area, index });
}

pub(crate) fn menu_type(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, character: char) {
    runtime.context_state(cx, ShellEvent::TypeContext(character));
}

pub(crate) fn menu_backspace(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.context_state(cx, ShellEvent::BackspaceContext);
}

pub(crate) fn menu_escape(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.context_state(cx, ShellEvent::EscapeContext);
}

pub(crate) fn menu_activate(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, area: MenuArea, index: Option<usize>) {
    runtime.activate_context(cx, area, index);
}

pub(crate) fn menu_open_selected(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    if let Some(index) = runtime.state.context_menu().and_then(crate::shell::context_menu::ContextMenu::selected) {
        runtime.context_state(cx, ShellEvent::OpenContextSubmenu(index));
    }
}

pub(crate) fn menu_close_submenu(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.context_state(cx, ShellEvent::CloseContextSubmenu);
}
