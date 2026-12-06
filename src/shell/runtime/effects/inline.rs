//! Inline editor layer and submission effects.

use super::super::ShellRuntime;
use crate::shell::inline_edit::InlineEdit;
use opentui::prelude::App;
use std::path::{Path, PathBuf};

pub(crate) fn changed(runtime: &mut ShellRuntime, app: &App) {
    runtime.sync_inline(app);
}

pub(crate) fn closed(runtime: &mut ShellRuntime, app: &App) {
    runtime.hide_inline(app);
}

pub(crate) fn submitted(runtime: &mut ShellRuntime, app: &App, edit: &InlineEdit, target: Option<PathBuf>) {
    runtime.submit_inline_effect(app, edit, target);
}

pub(crate) fn cancelled(runtime: &mut ShellRuntime, app: &App, placeholder: &Path) {
    runtime.cancel_inline_effect(app, placeholder);
}
