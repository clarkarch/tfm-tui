//! File-area sort effects.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::browser::SortMode;
use opentui::prelude::App;

pub(crate) fn sort_chosen(runtime: &mut ShellRuntime, app: &App, mode: SortMode) {
    let event = if mode == runtime.active_pane_mut().tabs.browser().preferences().sort {
        BrowserEvent::ReverseSort
    } else {
        BrowserEvent::SetSort(mode)
    };
    runtime.apply_browser_event(app, event);
}
