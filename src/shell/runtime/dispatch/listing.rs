//! Listing pages, failures, loading placeholders, and stats events.

use super::super::ShellRuntime;
use opentui::prelude::Cx;

pub(crate) fn listing_batch(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    entries: &[crate::fs::listing::Entry],
    done: bool,
) {
    runtime.apply_listing_batch(cx.app(), generation, entries.to_vec(), done);
}

pub(crate) fn listing_failed(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    error: &crate::fs::listing::ListingError,
) {
    runtime.apply_listing_failed(cx.app(), generation, error.clone());
}

pub(crate) fn loading_placeholder_due(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64) {
    runtime.show_loading_placeholder(cx.app(), generation);
}

pub(crate) fn stats_due(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64) {
    runtime.apply_stats_due(cx.app(), generation);
}

pub(crate) fn stats_settled(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    updates: &[crate::fs::listing::StatUpdate],
    full: bool,
) {
    runtime.apply_stats_settle(cx.app(), generation, updates, full);
}
