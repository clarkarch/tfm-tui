//! Sort-mode labels and key translation.

use super::{SORT_MODIFIED_ROLE, SORT_NAME_ROLE, SORT_SIZE_ROLE, SORT_TYPE_ROLE, SortMenuMove, SortMode};

/// The semantic icon role for one sort mode.
pub(super) fn sort_mode_role(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Name => SORT_NAME_ROLE,
        SortMode::Size => SORT_SIZE_ROLE,
        SortMode::Modified => SORT_MODIFIED_ROLE,
        SortMode::Type => SORT_TYPE_ROLE,
    }
}

/// The visible label for one sort mode row.
pub(super) const fn sort_label(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Name => "Name",
        SortMode::Size => "Size",
        SortMode::Modified => "Modified",
        SortMode::Type => "Type",
    }
}

/// The sort-menu movement for one structural key, when it maps to one.
pub(crate) fn sort_move_for_key(key: &opentui::prelude::KeyEvent) -> Option<SortMenuMove> {
    if key.matches("up") {
        Some(SortMenuMove::Previous)
    } else if key.matches("down") {
        Some(SortMenuMove::Next)
    } else if key.matches("home") {
        Some(SortMenuMove::First)
    } else if key.matches("end") {
        Some(SortMenuMove::Last)
    } else {
        None
    }
}
