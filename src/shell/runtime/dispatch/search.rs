//! Search typing, submission, streamed batches, and worker settles.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::fs::search::{SearchHit, SearchOutcome};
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

/// Apply one streamed hit batch and refresh the live progress line.
pub(crate) fn batch(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    hits: Vec<SearchHit>,
    visited: usize,
) {
    runtime.search_batch(cx.app(), generation, hits, visited);
}

pub(crate) fn settled(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64, outcome: &SearchOutcome) {
    // A late settle from a replaced walk must not clear the newer walk's line.
    let current = runtime.active_pane_mut().tabs.browser().search_generation() == generation;
    runtime.apply_browser_event(cx.app(), BrowserEvent::SearchLoaded { generation, outcome: outcome.clone() });
    if current {
        super::status::clear_progress(runtime, cx.app());
    }
}
