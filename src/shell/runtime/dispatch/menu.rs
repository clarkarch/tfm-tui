//! Floating menu opens and menu keys.

use super::super::{MenuKey, ShellRuntime};
use crate::shell::state::{MenuOpenSource, ShellEvent};
use opentui::prelude::Cx;

pub(crate) fn open(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, source: MenuOpenSource) {
    let settings = runtime.theme.request().settings();
    runtime.apply_state_event(cx, ShellEvent::OpenMenu { source, settings });
}

pub(crate) fn key(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, key: MenuKey) {
    runtime.handle_menu_key(cx, key);
}
