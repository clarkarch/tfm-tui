//! The shell notice row.

use super::super::ShellRuntime;
use crate::shell::state::ShellNotice;
use opentui::prelude::App;

pub(crate) fn set(runtime: &mut ShellRuntime, app: &App, notice: Option<&ShellNotice>) {
    runtime.view.set_notice(notice);
    // The notice row shifts the bar down, so an open sort popup
    // must re-anchor below the bar's new row.
    runtime.sync_top_bar(app);
}
