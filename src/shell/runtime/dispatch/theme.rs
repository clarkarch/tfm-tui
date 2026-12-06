//! Theme events.

use super::super::ShellRuntime;
use crate::theme::ThemeEvent;
use opentui::prelude::Cx;

pub(crate) fn handle(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, event: &ThemeEvent) {
    runtime.handle_theme(cx, event);
}
