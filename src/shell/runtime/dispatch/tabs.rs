//! Tab strip pointer inputs.

use super::super::ShellRuntime;
use crate::shell::tab_strip_view::TabInput;
use opentui::prelude::Cx;

pub(crate) fn input(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, input: TabInput) {
    runtime.handle_tab_input(cx, input);
}
