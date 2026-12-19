//! Session save timer and worker results.

use super::super::ShellRuntime;
use opentui::prelude::Cx;

pub(crate) fn save_due(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64) {
    runtime.session_save_due(cx.app(), generation);
}

pub(crate) fn saved(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64, result: &Result<(), String>) {
    runtime.session_saved(cx.app(), generation, result);
}
