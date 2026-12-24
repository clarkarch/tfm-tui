//! Persistent undo journal worker results.

use super::super::ShellRuntime;
use opentui::prelude::Cx;

pub(crate) fn saved(runtime: &mut ShellRuntime, _cx: &mut Cx<'_>, generation: u64, result: &Result<(), String>) {
    runtime.journal_saved(generation, result);
}
