//! Search typing, submission, and worker settles.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use opentui::prelude::Cx;

pub(crate) fn type_char(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, character: char) {
    runtime.type_search(cx, character);
}

pub(crate) fn submit(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.activate_search(cx);
}

pub(crate) fn due(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64) {
    runtime.apply_browser_event(cx.app(), BrowserEvent::SearchDue { generation });
}

pub(crate) fn filter_ranked(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    listing_generation: u64,
    paths: &[std::path::PathBuf],
) {
    runtime.apply_browser_event(
        cx.app(),
        BrowserEvent::FilterRanked { generation, listing_generation, paths: paths.to_vec() },
    );
}

pub(crate) fn settled(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    outcome: &crate::fs::search::SearchOutcome,
) {
    runtime.apply_browser_event(cx.app(), BrowserEvent::SearchLoaded { generation, outcome: outcome.clone() });
}
