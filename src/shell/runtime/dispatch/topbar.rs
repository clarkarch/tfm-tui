//! Top-bar clicks, hovers, and toolbar input events.

use super::super::ShellRuntime;
use crate::shell::state::ShellEvent;
use crate::shell::top_bar::{TopBarClick, TopBarHover};
use opentui::prelude::Cx;

pub(crate) fn click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, click: TopBarClick) {
    runtime.handle_top_bar_click(cx, click);
}

pub(crate) fn sort_right_click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    if runtime.state.context_settings().enabled() {
        runtime.apply_state_event(cx, ShellEvent::CloseContextMenu);
        runtime.handle_top_bar_click(cx, TopBarClick::Sort);
    }
}

pub(crate) fn hover(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, target: TopBarHover, hovered: bool) {
    runtime.handle_top_bar_hover(cx.app(), target, hovered);
}

pub(crate) fn toolbar_changed(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, value: &str) {
    runtime.handle_toolbar_changed(cx, value);
}

pub(crate) fn toolbar_submit(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, value: &str) {
    runtime.handle_toolbar_submit(cx, value);
}
