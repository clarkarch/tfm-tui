//! Entry ordering and ranking for the browser.
//!
//! One comparator order is shared by the streaming merge, the full sort, and
//! the search ranking, so a merged page has exactly the order a full sort
//! would give.

use super::geometry::display_name;
use super::{Entry, Preferences, SortDirection, SortMode, is_hidden};
use crate::fs::search::{SearchHit, match_name};
use std::cmp::Ordering;
use std::os::unix::ffi::OsStrExt;

/// Ranking indices for an open folder: visible entries that match `query`,
/// ordered directories first, then match rank, then the active sort.
#[must_use]
pub fn rank_filtered(entries: &[Entry], query: &str, preferences: Preferences) -> Vec<usize> {
    let mut ranked: Vec<(usize, &Entry, crate::fs::search::Rank)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| preferences.show_hidden || !is_hidden(entry))
        .filter_map(|(index, entry)| match_name(&display_name(&entry.name), query).map(|rank| (index, entry, rank)))
        .collect();
    ranked.sort_by(|(_, left, left_rank), (_, right, right_rank)| {
        left.kind
            .rank()
            .cmp(&right.kind.rank())
            .then_with(|| crate::fs::search::compare_ranks(left_rank, right_rank))
            .then_with(|| compare_sort_tail(left, right, preferences))
    });
    ranked.into_iter().map(|(index, _, _)| index).collect()
}

pub(crate) fn sort_entries(entries: &mut [Entry], preferences: Preferences) {
    entries.sort_by(|left, right| compare_entries(left, right, preferences));
}

/// The one entry order: folder-first, then the active sort, then raw name
/// bytes. The streaming merge and the sort both use it, so a merged page has
/// exactly the order a full sort would give.
pub(crate) fn compare_entries(left: &Entry, right: &Entry, preferences: Preferences) -> Ordering {
    left.kind.rank().cmp(&right.kind.rank()).then_with(|| compare_sort_tail(left, right, preferences))
}

/// Compare two extension keys with the one shared ordering, without
/// allocating a lowercased string per comparison.
pub(crate) fn compare_extensions(left: &Entry, right: &Entry) -> Ordering {
    crate::fs::name::compare_extension_keys(&left.path, &right.path)
}

/// Compare two optional metadata values in the requested direction, always
/// keeping missing metadata after entries that have a value.
fn compare_optional<T: Ord>(left: Option<T>, right: Option<T>, descending: bool) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => {
            if descending {
                right.cmp(&left)
            } else {
                left.cmp(&right)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// The active sort comparator, direction applied, ending with raw name bytes.
pub(crate) fn compare_sort_tail(left: &Entry, right: &Entry, preferences: Preferences) -> Ordering {
    let descending = match preferences.sort {
        SortMode::Name | SortMode::Type => false,
        SortMode::Size | SortMode::Modified => true,
    } ^ (preferences.direction == SortDirection::Descending);
    let secondary = match preferences.sort {
        SortMode::Name => {
            let order = left.name.as_bytes().cmp(right.name.as_bytes());
            if descending { order.reverse() } else { order }
        }
        SortMode::Size => compare_optional(left.size, right.size, descending),
        SortMode::Modified => compare_optional(left.modified, right.modified, descending),
        SortMode::Type => {
            let order = compare_extensions(left, right);
            if descending { order.reverse() } else { order }
        }
    };
    secondary.then_with(|| left.name.as_bytes().cmp(right.name.as_bytes()))
}

/// Compare two recursive hits with directories first, then the match rank,
/// then the active sort, then raw name bytes.
pub(crate) fn compare_search_hits(left: &SearchHit, right: &SearchHit, preferences: Preferences) -> Ordering {
    left.entry
        .kind
        .rank()
        .cmp(&right.entry.kind.rank())
        .then_with(|| crate::fs::search::compare_ranks(&left.rank, &right.rank))
        .then_with(|| compare_sort_tail(&left.entry, &right.entry, preferences))
}
