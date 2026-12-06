//! Listing settles, loading placeholders, and stats events.

use super::super::ShellRuntime;
use opentui::prelude::Cx;

pub(crate) fn listing_settled(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    outcome: &super::super::listing::ListingOutcome,
    full: bool,
) {
    runtime.apply_listing_settle(cx.app(), generation, outcome.clone(), full);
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
