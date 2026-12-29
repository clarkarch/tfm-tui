//! Search typing, submission, streamed batches, and worker settles.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::fs::search::{SearchHit, SearchOutcome};
use crate::panes::layout::PaneSide;
use opentui::prelude::Cx;

/// The slot that currently holds the pane one worker event was stamped for.
///
/// The pane identity travels with its contents across a `SwapForSingle`, so
/// resolving it at dispatch delivers a late batch or settle to the pane that
/// owns the walk instead of the slot it was spawned from.
pub(in crate::shell::runtime) fn owning_side(runtime: &ShellRuntime, pane_generation: u64) -> Option<PaneSide> {
    [PaneSide::First, PaneSide::Second].into_iter().find(|side| runtime.pane(*side).pane_generation == pane_generation)
}

/// Whether an event stamped for one pane epoch still owns the pane it was
/// routed to.
///
/// A tab switch bumps the epoch, so a walk that started in the leaving tab
/// can never settle into the entering one even when both browsers happen to
/// share a generation number.
fn stale(runtime: &ShellRuntime, epoch: u64) -> bool {
    epoch != runtime.active_pane().listing_epoch
}

pub(crate) fn type_char(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, character: char) {
    runtime.type_search(cx, character);
}

pub(crate) fn submit(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.activate_search(cx);
}

pub(crate) fn due(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, epoch: u64, generation: u64) {
    if stale(runtime, epoch) {
        return;
    }
    runtime.apply_browser_event(cx.app(), BrowserEvent::SearchDue { generation });
}

pub(crate) fn filter_ranked(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    epoch: u64,
    generation: u64,
    listing_generation: u64,
    paths: &[std::path::PathBuf],
) {
    if stale(runtime, epoch) {
        return;
    }
    runtime.apply_browser_event(
        cx.app(),
        BrowserEvent::FilterRanked { generation, listing_generation, paths: paths.to_vec() },
    );
}

/// Apply one streamed hit batch and refresh the live progress line.
pub(crate) fn batch(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    epoch: u64,
    generation: u64,
    hits: Vec<SearchHit>,
    visited: usize,
) {
    if stale(runtime, epoch) {
        return;
    }
    runtime.search_batch(cx.app(), generation, hits, visited);
}

pub(crate) fn settled(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    epoch: u64,
    generation: u64,
    outcome: &SearchOutcome,
) {
    if stale(runtime, epoch) {
        return;
    }
    // A late settle from a replaced walk must not clear the newer walk's line.
    let current = runtime.active_pane_mut().tabs.browser().search_generation() == generation;
    runtime.apply_browser_event(cx.app(), BrowserEvent::SearchLoaded { generation, outcome: outcome.clone() });
    if current {
        super::status::clear_progress(runtime, cx.app());
    }
}
