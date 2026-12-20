//! Pure navigation history for one browser pane.
//!
//! The history is an instance owned by the active pane, not a process
//! singleton. The browser remains the owner of the current location; history
//! owns the ordered navigation record and its cursor. One transition owner
//! applies every event.
//!
//! ## States
//!
//! - `Empty` has no entry and cannot move backward or forward.
//! - `Ready` holds at least one entry and a cursor that names an existing
//!   entry.
//!
//! ## Events
//!
//! - `Visit { location, selected }` records a fresh navigation.
//! - `Back` moves the cursor toward the first entry.
//! - `Forward` moves the cursor toward the last entry.
//!
//! ## Effects
//!
//! - `Navigate { location, selected }` replays a stored entry after a cursor
//!   move.
//! - `None` when nothing moves or a visit only records intent.
//!
//! ## Invariants
//!
//! 1. `Empty` has no current entry and cannot move backward or forward.
//! 2. `Ready` always has at least one entry.
//! 3. In `Ready`, the cursor always names an existing entry.
//! 4. A fresh visit truncates the forward branch before appending.
//! 5. Adjacent duplicate locations are not appended; a repeated visit may
//!    update the current entry's selected path.
//! 6. Back at the first entry changes nothing.
//! 7. Forward at the last entry changes nothing.
//! 8. A back or forward move returns the stored location and selected path
//!    without changing either entry.
//! 9. The launch location is the first history entry.
//! 10. History state is per pane and has one transition owner.
//! 11. At most `HISTORY_MAX` entries are kept. The oldest is dropped first,
//!     and the cursor still names the same entry after the shift.

use crate::fs::location::Location;
use std::path::PathBuf;

/// The most entries one history keeps.
///
/// The record is the reachable back branch and every entry is persisted into
/// the session document, so it is bounded: a visit past the cap drops the
/// oldest entry and the cursor shifts with it. Without this, one tab's history
/// grows without limit in memory and on disk.
const HISTORY_MAX: usize = 128;

/// One recorded navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// The visited location.
    pub location: Location,
    /// The path to focus after returning to this entry, when one was recorded.
    pub selected: Option<PathBuf>,
}

/// The ordered navigation record and its cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum History {
    /// No navigation has been recorded yet.
    Empty,
    /// At least one entry exists and the cursor names one of them.
    Ready {
        /// The ordered entries, oldest first.
        entries: Vec<HistoryEntry>,
        /// The index of the current entry.
        cursor: usize,
    },
}

/// An event that may change the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryEvent {
    /// Record a fresh navigation intent.
    Visit {
        /// The location being opened.
        location: Location,
        /// The path to focus when this entry is later replayed.
        selected: Option<PathBuf>,
    },
    /// Move the cursor one entry toward the start.
    Back,
    /// Move the cursor one entry toward the end.
    Forward,
}

/// The effect the runtime applies after a history transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryEffect {
    /// Nothing to do.
    None,
    /// Replay the stored entry at the new cursor.
    Navigate {
        /// The location to open.
        location: Location,
        /// The path to focus after loading.
        selected: Option<PathBuf>,
    },
}

impl History {
    /// A history with no recorded navigation.
    #[must_use]
    pub const fn new() -> Self {
        Self::Empty
    }

    /// Apply one event and return the effect to run.
    pub fn transition(&mut self, event: HistoryEvent) -> HistoryEffect {
        match event {
            HistoryEvent::Visit { location, selected } => self.visit(location, selected),
            HistoryEvent::Back => self.move_cursor(false),
            HistoryEvent::Forward => self.move_cursor(true),
        }
    }

    /// Whether a backward move is possible.
    #[must_use]
    pub const fn can_back(&self) -> bool {
        match self {
            Self::Empty => false,
            Self::Ready { cursor, .. } => *cursor > 0,
        }
    }

    /// Whether a forward move is possible.
    #[must_use]
    pub fn can_forward(&self) -> bool {
        match self {
            Self::Empty => false,
            Self::Ready { entries, cursor } => cursor.saturating_add(1) < entries.len(),
        }
    }

    /// Every recorded entry, oldest first.
    #[must_use]
    pub fn entries(&self) -> &[HistoryEntry] {
        match self {
            Self::Empty => &[],
            Self::Ready { entries, .. } => entries,
        }
    }

    /// The index of the current entry, or zero for an empty history.
    #[must_use]
    pub fn cursor(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Ready { cursor, .. } => *cursor,
        }
    }

    /// Rebuild a history from restored entries.
    ///
    /// An empty list restores `Empty`; a cursor out of range clamps to the
    /// last entry, so a restored tab can never name a missing entry. A
    /// document written by an older build may exceed the cap, so the oldest
    /// entries are dropped and the cursor moves with them.
    #[must_use]
    pub fn restore(entries: Vec<HistoryEntry>, cursor: usize) -> Self {
        if entries.is_empty() {
            return Self::Empty;
        }
        let mut entries = entries;
        let cursor = cursor.min(entries.len().saturating_sub(1));
        let excess = entries.len().saturating_sub(HISTORY_MAX);
        if excess > 0 {
            entries.drain(..excess);
        }
        Self::Ready { entries, cursor: cursor.saturating_sub(excess) }
    }

    /// The current entry, when one exists.
    #[must_use]
    pub fn current(&self) -> Option<&HistoryEntry> {
        match self {
            Self::Empty => None,
            Self::Ready { entries, cursor } => entries.get(*cursor),
        }
    }

    fn visit(&mut self, location: Location, selected: Option<PathBuf>) -> HistoryEffect {
        let entry = HistoryEntry { location, selected };
        match self {
            Self::Empty => {
                *self = Self::Ready { entries: vec![entry], cursor: 0 };
            }
            Self::Ready { entries, cursor } => {
                if entries.get(*cursor).is_some_and(|current| current.location == entry.location) {
                    // A repeated visit updates the current entry's selected
                    // path without appending an adjacent duplicate.
                    if let Some(current) = entries.get_mut(*cursor) {
                        current.selected = entry.selected;
                    }
                    return HistoryEffect::None;
                }
                // A fresh visit forks: drop the forward branch, then append.
                entries.truncate(cursor.saturating_add(1));
                entries.push(entry);
                // The oldest entries go first, so the cursor keeps naming the
                // newly visited entry after the shift.
                let excess = entries.len().saturating_sub(HISTORY_MAX);
                if excess > 0 {
                    entries.drain(..excess);
                }
                *cursor = entries.len().saturating_sub(1);
            }
        }
        HistoryEffect::None
    }

    fn move_cursor(&mut self, forward: bool) -> HistoryEffect {
        let Self::Ready { entries, cursor } = self else {
            return HistoryEffect::None;
        };
        let next = if forward { cursor.saturating_add(1) } else { cursor.saturating_sub(1) };
        if next == *cursor || next >= entries.len() {
            return HistoryEffect::None;
        }
        *cursor = next;
        match entries.get(next) {
            Some(entry) => {
                HistoryEffect::Navigate { location: entry.location.clone(), selected: entry.selected.clone() }
            }
            None => HistoryEffect::None,
        }
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{HISTORY_MAX, History, HistoryEffect, HistoryEvent};
    use crate::fs::location::Location;
    use std::path::PathBuf;

    fn dir(path: &str) -> Location {
        Location::Directory(PathBuf::from(path))
    }

    fn visit(history: &mut History, path: &str) {
        history.transition(HistoryEvent::Visit { location: dir(path), selected: None });
    }

    #[test]
    fn an_empty_history_cannot_move() {
        let mut history = History::new();
        assert!(!history.can_back());
        assert!(!history.can_forward());
        assert_eq!(history.current(), None);
        assert_eq!(history.transition(HistoryEvent::Back), HistoryEffect::None);
        assert_eq!(history.transition(HistoryEvent::Forward), HistoryEffect::None);
    }

    #[test]
    fn the_launch_location_is_the_first_entry() {
        let mut history = History::new();
        visit(&mut history, "/launch");
        assert_eq!(history.current().expect("an entry").location, dir("/launch"));
        assert!(!history.can_back());
        assert!(!history.can_forward());
    }

    #[test]
    fn a_fresh_visit_appends_an_entry() {
        let mut history = History::new();
        visit(&mut history, "/a");
        visit(&mut history, "/b");
        assert!(history.can_back());
        assert!(!history.can_forward());
        assert_eq!(history.current().expect("an entry").location, dir("/b"));
    }

    #[test]
    fn back_and_forward_move_the_cursor_and_replay_stored_entries() {
        let mut history = History::new();
        visit(&mut history, "/a");
        history.transition(HistoryEvent::Visit { location: dir("/b"), selected: Some(PathBuf::from("/b/keep")) });

        let back = history.transition(HistoryEvent::Back);
        assert_eq!(back, HistoryEffect::Navigate { location: dir("/a"), selected: None });
        assert!(history.can_forward());

        let forward = history.transition(HistoryEvent::Forward);
        assert_eq!(forward, HistoryEffect::Navigate { location: dir("/b"), selected: Some(PathBuf::from("/b/keep")) });
    }

    #[test]
    fn back_at_the_start_and_forward_at_the_end_change_nothing() {
        let mut history = History::new();
        visit(&mut history, "/a");
        let before = history.clone();
        assert_eq!(history.transition(HistoryEvent::Back), HistoryEffect::None);
        assert_eq!(history, before);

        visit(&mut history, "/b");
        let before = history.clone();
        assert_eq!(history.transition(HistoryEvent::Forward), HistoryEffect::None);
        assert_eq!(history, before);
    }

    #[test]
    fn a_fresh_visit_after_back_truncates_the_forward_branch() {
        let mut history = History::new();
        visit(&mut history, "/a");
        visit(&mut history, "/b");
        visit(&mut history, "/c");
        history.transition(HistoryEvent::Back);
        history.transition(HistoryEvent::Back);

        visit(&mut history, "/fork");

        assert_eq!(history.current().expect("an entry").location, dir("/fork"));
        assert!(!history.can_forward(), "the old forward branch is gone");
        assert_eq!(
            history.transition(HistoryEvent::Back),
            HistoryEffect::Navigate { location: dir("/a"), selected: None }
        );
        assert_eq!(history.transition(HistoryEvent::Back), HistoryEffect::None);
    }

    #[test]
    fn a_repeated_current_location_does_not_append_a_duplicate() {
        let mut history = History::new();
        visit(&mut history, "/a");
        visit(&mut history, "/a");
        assert!(!history.can_back());
        assert_eq!(history.transition(HistoryEvent::Back), HistoryEffect::None);
    }

    #[test]
    fn a_repeated_visit_updates_the_current_selected_path() {
        let mut history = History::new();
        history.transition(HistoryEvent::Visit { location: dir("/a"), selected: Some(PathBuf::from("/a/old")) });
        history.transition(HistoryEvent::Visit { location: dir("/a"), selected: Some(PathBuf::from("/a/new")) });
        assert_eq!(history.current().expect("an entry").selected, Some(PathBuf::from("/a/new")));
        assert!(!history.can_back());
    }

    #[test]
    fn a_restored_history_clamps_its_cursor_and_rejects_an_empty_list() {
        let entries = vec![
            super::HistoryEntry { location: dir("/a"), selected: None },
            super::HistoryEntry { location: dir("/b"), selected: Some(PathBuf::from("/b/x")) },
        ];
        let restored = History::restore(entries, 9);
        assert_eq!(restored.cursor(), 1);
        assert_eq!(restored.entries().len(), 2);
        assert!(restored.can_back());
        assert!(!restored.can_forward());

        assert_eq!(History::restore(Vec::new(), 3), History::Empty);
    }

    #[test]
    fn the_history_stays_at_its_cap_with_a_valid_cursor() {
        let mut history = History::new();
        let total = HISTORY_MAX + 10;
        for index in 0..total {
            visit(&mut history, &format!("/{index}"));
        }
        assert_eq!(history.entries().len(), HISTORY_MAX, "the record is bounded");
        assert_eq!(history.cursor(), HISTORY_MAX - 1, "the cursor names the newest entry");
        assert_eq!(history.current().expect("an entry").location, dir(&format!("/{}", total - 1)));

        while history.can_back() {
            history.transition(HistoryEvent::Back);
        }
        assert_eq!(history.cursor(), 0, "the cursor stays inside the retained window");
        assert_eq!(
            history.current().expect("an entry").location,
            dir("/10"),
            "the ten oldest visits were dropped, not the newest"
        );
    }

    #[test]
    fn a_restored_history_is_capped_and_keeps_its_cursor_on_the_same_entry() {
        let total = HISTORY_MAX + 5;
        let entries: Vec<super::HistoryEntry> = (0..total)
            .map(|index| super::HistoryEntry { location: dir(&format!("/{index}")), selected: None })
            .collect();
        let restored = History::restore(entries, total - 1);
        assert_eq!(restored.entries().len(), HISTORY_MAX);
        assert_eq!(restored.cursor(), HISTORY_MAX - 1);
        assert_eq!(restored.current().expect("an entry").location, dir(&format!("/{}", total - 1)));
    }

    #[test]
    fn stored_selected_paths_survive_back_and_forward() {
        let mut history = History::new();
        history.transition(HistoryEvent::Visit { location: dir("/a"), selected: Some(PathBuf::from("/a/x")) });
        history.transition(HistoryEvent::Visit { location: dir("/b"), selected: Some(PathBuf::from("/b/y")) });

        history.transition(HistoryEvent::Back);
        assert_eq!(history.current().expect("an entry").selected, Some(PathBuf::from("/a/x")));
        history.transition(HistoryEvent::Forward);
        assert_eq!(history.current().expect("an entry").selected, Some(PathBuf::from("/b/y")));
    }
}
