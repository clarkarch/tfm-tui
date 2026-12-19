//! Toolbar and search-box mode effects.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::shell::state::ToolbarMode;
use opentui::prelude::App;

pub(crate) fn changed(runtime: &mut ShellRuntime, app: &App) {
    runtime.sync_top_bar(app);
    // Leaving Search mode always closes its browser query, so the
    // box and the results can never drift apart.
    let searching = runtime.state.toolbar_mode() == Some(&ToolbarMode::Search);
    if !searching && matches!(runtime.active_pane_mut().tabs.browser().search(), crate::browser::Search::Open { .. }) {
        runtime.apply_browser_event(app, BrowserEvent::CloseSearch);
    }
}
