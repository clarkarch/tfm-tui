//! Listing arrival: how a directory read becomes the browser's entries.
//!
//! ## States
//!
//! `Loading` waits for the first page. The first batch moves it to
//! `Streaming`, which keeps growing until a batch with `done` closes it into
//! `Ready`. A failure that receives no entry restores the rollback or settles
//! into `Failed`; a failure after content also closes the partial stream into
//! `Ready`, settles it like a final page, and toasts.
//!
//! ## Events
//!
//! - `ListingBatch { generation, entries, done }` appends one page of a
//!   matching generation.
//! - `ListingFailed { generation, error }` ends a read.
//! - `LoadingPlaceholderShown { generation }` promotes the quiet stage.
//! - `StatsLoaded { generation, updates, resort }` patches metadata by path.
//! - `Refresh` and `Navigate` start a new generation and snapshot the
//!   rollback.
//!
//! ## Invariants
//!
//! - A batch of an older generation, or one that arrives after the stream
//!   closed (`Ready`) or failed, changes nothing.
//! - The first batch applies the focus request; later batches keep a visible
//!   focused path and otherwise leave no focus, never selecting another entry.
//! - Entries are appended and re-sorted with the active preferences after
//!   every batch, so the listing is ordered at every intermediate size.
//! - The selection is pruned only when the stream closes, so a selected path
//!   that has not arrived yet survives.
//! - `done` and a failure after content are the closers, and both run the
//!   final settle: search re-arm, filter re-arm, focus restore, selection
//!   prune, and pending selection apply. A failed read can send no final page,
//!   so leaving the stream open would strand every one of those.
//! - A refresh keeps the previous listing as the rollback, so a failed
//!   refresh restores it instead of blanking the file area.

use super::{
    Browser, Effect, FilterPhase, Focus, FocusRequest, LoadingStage, Location, Phase, Search, SearchScope,
    compare_entries, sort_entries,
};
use crate::fs::listing::{Entry, ListingError};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::PathBuf;

/// The last good state a failed refresh or navigation restores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rollback {
    location: Location,
    pub(super) phase: Phase,
    focus: Focus,
    selection: BTreeSet<PathBuf>,
    generation: u64,
}

impl Browser {
    pub(super) fn navigate(&mut self, location: Location, focus: FocusRequest) -> Effect {
        self.close_search_scope();
        self.capture_rollback();
        self.pending_selection = None;
        self.location = location;
        self.selection.clear();
        self.focus = Focus::None;
        self.generation = self.generation.saturating_add(1);
        self.phase = Phase::Loading { focus, stage: LoadingStage::Quiet };
        Effect::Load { location: self.location.clone(), generation: self.generation }
    }

    /// Keep the first settled state across a burst of overlapping navigation.
    ///
    /// A second navigation while a read runs must not snapshot its unserved
    /// `Loading` phase over the last good listing. A partial stream is only
    /// used when there is nothing better: it fills an empty rollback, but it
    /// never replaces a complete one.
    fn capture_rollback(&mut self) {
        // A loading phase has no settled state to fall back to, so a failed
        // refresh must fail instead of restoring a spinner that never resolves.
        if matches!(self.phase, Phase::Loading { .. }) {
            return;
        }
        if self.rollback.is_none() || matches!(self.phase, Phase::Ready { .. }) {
            self.rollback = Some(self.snapshot_rollback());
        }
    }

    fn snapshot_rollback(&self) -> Rollback {
        Rollback {
            location: self.location.clone(),
            phase: self.phase.clone(),
            focus: self.focus.clone(),
            selection: self.selection.clone(),
            generation: self.generation,
        }
    }

    /// Append one page and close the stream when this is the final one.
    pub(super) fn listing_batch(&mut self, generation: u64, mut entries: Vec<Entry>, done: bool) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let streamed = match &self.phase {
            Phase::Loading { .. } => false,
            Phase::Streaming { .. } => true,
            // A closed stream and a failed read own the generation; a late
            // batch must not reopen either.
            Phase::Ready { .. } | Phase::Failed { .. } => return Effect::None,
        };
        let filtered = self.filtered_paths();
        sort_entries(&mut entries, self.preferences);
        if streamed {
            // The page is sorted and the current entries are sorted, so a
            // linear merge gives the same order a full sort would, without
            // re-sorting the whole listing for every page.
            let current = match &self.phase {
                Phase::Streaming { entries, .. } => std::sync::Arc::clone(entries),
                Phase::Loading { .. } | Phase::Ready { .. } | Phase::Failed { .. } => return Effect::None,
            };
            let combined = merge_sorted(&current, entries, self.preferences);
            let Phase::Streaming { entries: current, .. } = &mut self.phase else {
                return Effect::None;
            };
            // `Arc<[Entry]>` cannot grow in place, so one batch costs one
            // rebuild of the shared slice; the stats path still patches
            // through `Arc::make_mut` without copying.
            *current = std::sync::Arc::from(combined);
            self.restore_filtered_paths(filtered);
            self.rebuild_visible();
            self.apply_stream_focus();
        } else {
            let Phase::Loading { focus, .. } = &self.phase else {
                return Effect::None;
            };
            let focus = focus.clone();
            self.phase = Phase::Streaming { focus: focus.clone(), entries: std::sync::Arc::from(entries) };
            self.restore_filtered_paths(filtered);
            self.rebuild_visible();
            self.restore_focus(focus);
        }
        if !done {
            return Effect::None;
        }
        let request = match &self.phase {
            Phase::Streaming { focus, .. } => focus.clone(),
            Phase::Loading { .. } | Phase::Ready { .. } | Phase::Failed { .. } => return Effect::None,
        };
        self.settle_stream(request, streamed)
    }

    /// Close a stream that can receive no further page and run the final
    /// settle.
    ///
    /// The partial entries become a `Ready` listing, the rollback is dropped,
    /// and the same search re-arm, filter re-arm, focus restore, selection
    /// prune, and pending selection apply as a final page run here.
    fn settle_stream(&mut self, request: FocusRequest, streamed: bool) -> Effect {
        let Phase::Streaming { entries, .. } = &self.phase else {
            return Effect::None;
        };
        let entries = std::sync::Arc::clone(entries);
        self.phase = Phase::Ready { entries };
        self.rollback = None;
        self.rebuild_visible();
        // A streamed navigation that asked for no focus keeps that promise
        // until the user focuses or selects something; otherwise the final
        // settle preserves what the user chose while pages arrived.
        let request = if streamed {
            if matches!(request, FocusRequest::Skip) && self.focus == Focus::None && self.selection.is_empty() {
                FocusRequest::Skip
            } else {
                FocusRequest::Preserve
            }
        } else {
            request
        };
        let effect = if let Search::Open { query, scope: SearchScope::Recursive(_) } = &self.search
            && !query.is_empty()
        {
            self.start_walk_phase();
            self.repair_search_focus(true);
            self.effect_after_search()
        } else if matches!(self.search, Search::Open { .. }) {
            self.repair_search_focus(true);
            self.rearm_filter()
        } else {
            self.restore_focus(request);
            Effect::None
        };
        self.prune_selection();
        if let Some(paths) = self.pending_selection.take() {
            self.apply_selection(paths);
        }
        effect
    }

    /// Apply a requested launch or history target that arrives on a later page.
    ///
    /// While no entry is focused yet, a pending `Path` or `PathAndSelect`
    /// request waits for its target to land in the stream. A user move already
    /// set a focus, so it is never stolen.
    fn apply_stream_focus(&mut self) {
        let (target, select) = match &self.phase {
            Phase::Streaming { focus: FocusRequest::Path(path), .. } => (path.clone(), false),
            Phase::Streaming { focus: FocusRequest::PathAndSelect(path), .. } => (path.clone(), true),
            Phase::Loading { .. } | Phase::Streaming { .. } | Phase::Ready { .. } | Phase::Failed { .. } => {
                return self.keep_visible_focus();
            }
        };
        if matches!(self.focus, Focus::None) && self.visible_paths().contains(&target.as_path()) {
            if select {
                self.selection.clear();
                self.selection.insert(target.clone());
            }
            self.focus = Focus::Entry { path: target, anchor: None };
        }
        self.keep_visible_focus();
    }

    /// Keep the focused path when it is still visible, otherwise leave no
    /// focus. A later page never selects a different entry on the user's
    /// behalf.
    fn keep_visible_focus(&mut self) {
        let (focus_visible, anchor_visible) = {
            let paths = self.visible_paths();
            let Focus::Entry { path, anchor } = &self.focus else {
                return;
            };
            (paths.contains(&path.as_path()), anchor.as_ref().is_none_or(|anchor| paths.contains(&anchor.as_path())))
        };
        if !focus_visible {
            self.focus = Focus::None;
            return;
        }
        if !anchor_visible && let Focus::Entry { anchor, .. } = &mut self.focus {
            *anchor = None;
        }
    }

    pub(super) fn listing_failed(&mut self, generation: u64, error: ListingError) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let message = format!("{} failed: {error}", self.location.label());
        let streaming_focus = match &self.phase {
            Phase::Streaming { entries, focus, .. } if !entries.is_empty() => Some(focus.clone()),
            _ => None,
        };
        if let Some(request) = streaming_focus {
            // A partial directory is still usable, so it never throws the user
            // back to the previous folder; the failure is only toasted. The
            // failed read can send no final page, so the partial stream is
            // closed and settled here instead of staying open forever.
            let then = self.settle_stream(request, true);
            return if then == Effect::None {
                Effect::Error(message)
            } else {
                Effect::ErrorThen { message, then: Box::new(then) }
            };
        }
        self.pending_selection = None;
        if let Some(rollback) = self.rollback.take() {
            self.location = rollback.location;
            self.phase = rollback.phase;
            self.focus = rollback.focus;
            self.selection = rollback.selection;
            self.generation = rollback.generation;
            self.rebuild_visible();
            // The failed load superseded a pending or ranking filter. The
            // restored ready listing still owes its rank, so re-arm it.
            let rearm = self.rearm_filter();
            let rearm = if rearm == Effect::None { self.effect_after_search() } else { rearm };
            return if rearm == Effect::None {
                Effect::Error(message)
            } else {
                Effect::ErrorThen { message, then: Box::new(rearm) }
            };
        }
        self.phase = Phase::Failed { error };
        self.visible = super::VisibleSet::All;
        self.focus = Focus::None;
        self.selection.clear();
        Effect::Error(message)
    }

    pub(super) fn loading_placeholder_shown(&mut self, generation: u64) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        if let Phase::Loading { stage, .. } = &mut self.phase {
            *stage = LoadingStage::Placeholder;
        }
        Effect::None
    }

    /// Patch metadata by path. Focus, selection, and order stay put unless a
    /// full pass makes the active sort order correct.
    pub(super) fn stats_loaded(
        &mut self,
        generation: u64,
        updates: &[crate::fs::listing::StatUpdate],
        resort: bool,
    ) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        if updates.is_empty() && !resort {
            return Effect::None;
        }
        let entries = match &mut self.phase {
            Phase::Streaming { entries, .. } | Phase::Ready { entries } => std::sync::Arc::make_mut(entries),
            Phase::Loading { .. } | Phase::Failed { .. } => return Effect::None,
        };
        // Index the small update window, then patch the listing in one pass:
        // no path-keyed map of every entry and no `PathBuf` clone per entry.
        let patch: std::collections::HashMap<&std::path::Path, &crate::fs::listing::StatUpdate> =
            updates.iter().map(|update| (update.path.as_path(), update)).collect();
        let mut kind_changed = false;
        for entry in entries.iter_mut() {
            let Some(update) = patch.get(entry.path.as_path()) else { continue };
            entry.access = update.access;
            entry.size = update.size;
            entry.modified = update.modified;
            entry.executable = update.executable;
            if let Some(kind) = update.kind {
                // A resolved link can jump the directory-first order, so a kind
                // patch re-sorts even when the pass was not a full one.
                kind_changed |= entry.kind != kind;
                entry.kind = kind;
            }
        }
        if resort || kind_changed {
            self.resort();
            self.sort_search_hits();
            self.rebuild_visible();
            return self.rearm_filter();
        }
        Effect::None
    }

    /// Re-sort the listing a phase owns with the active preferences.
    ///
    /// A filtered projection's indices are re-pointed by path across the
    /// reorder, so the old result set stays on screen until a new rank lands.
    pub(super) fn resort(&mut self) {
        let filtered = self.filtered_paths();
        let sorted = match &mut self.phase {
            Phase::Streaming { entries, .. } | Phase::Ready { entries } => {
                sort_entries(std::sync::Arc::make_mut(entries), self.preferences);
                true
            }
            Phase::Loading { .. } | Phase::Failed { .. } => false,
        };
        if sorted {
            self.restore_filtered_paths(filtered);
        }
    }

    /// Start a new read of the current location.
    ///
    /// The previous listing stays in the rollback, so a failed read restores
    /// it; the phase returns to `Loading` so the pages of the new read are
    /// applied instead of being mistaken for a closed stream.
    pub(super) fn refresh(&mut self) -> Effect {
        self.capture_rollback();
        self.generation = self.generation.saturating_add(1);
        self.phase = Phase::Loading { focus: FocusRequest::Preserve, stage: LoadingStage::Quiet };
        self.schedule_search_if_recursive();
        if let Search::Open { query, scope: SearchScope::Filter(phase) } = &mut self.search
            && !query.is_empty()
        {
            *phase = FilterPhase::Pending;
        }
        Effect::Load { location: self.location.clone(), generation: self.generation }
    }
}

/// Merge two sequences already ordered by [`compare_entries`].
///
/// Equal entries keep the left (older) one first, matching the stable sort of
/// the concatenation the merge replaces.
fn merge_sorted(current: &[Entry], page: Vec<Entry>, preferences: super::Preferences) -> Vec<Entry> {
    let mut merged = Vec::with_capacity(current.len().saturating_add(page.len()));
    let mut left = current.iter().peekable();
    let mut right = page.into_iter().peekable();
    loop {
        let take_left = match (left.peek(), right.peek()) {
            (Some(old), Some(new)) => compare_entries(old, new, preferences) != Ordering::Greater,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let next = if take_left { left.next().cloned() } else { right.next() };
        if let Some(entry) = next {
            merged.push(entry);
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::Browser;
    use crate::browser::{
        Effect, EntryKind, Event, FilterPhase, Focus, FocusMove, FocusRequest, LoadingStage, Location, Phase,
        Preferences, Search, SearchScope, SortDirection, SortMode, ViewMode,
    };
    use crate::fs::listing::{Entry, EntryAccess, ListingError, SymlinkKind};
    use rustix::io::Errno;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn prefs() -> Preferences {
        Preferences {
            show_hidden: false,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            zoom: 0,
            view: ViewMode::Grid,
        }
    }

    fn entry(name: &str, kind: EntryKind, size: Option<u64>) -> Entry {
        Entry {
            path: PathBuf::from(name),
            name: OsString::from(name),
            kind,
            access: EntryAccess::Unknown,
            size,
            modified: None,
            executable: false,
        }
    }

    fn started(entries: Vec<Entry>) -> Browser {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(Event::ListingBatch { generation, entries, done: true });
        // Move and selection tests start from a focused first entry; a bare
        // launch itself leaves the listing unfocused.
        browser.transition(Event::FocusFirst);
        browser
    }

    fn paths(browser: &Browser) -> Vec<PathBuf> {
        browser.visible_entries().iter().map(|entry| entry.path.clone()).collect()
    }

    fn focused(browser: &Browser) -> PathBuf {
        match browser.focus() {
            Focus::Entry { path, .. } => path.clone(),
            Focus::None => panic!("expected a focused entry"),
        }
    }

    fn generation_of(effect: &Effect) -> u64 {
        match effect {
            Effect::Load { generation, .. } => *generation,
            other => panic!("expected a load effect, got {other:?}"),
        }
    }

    fn search_open(browser: &Browser) -> (&str, &SearchScope) {
        match browser.search() {
            Search::Open { query, scope } => (query, scope),
            Search::Closed => panic!("expected an open search"),
        }
    }

    fn open_error() -> ListingError {
        ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS }
    }
    #[test]
    fn a_launch_leaves_the_listing_unfocused() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        assert!(matches!(browser.phase(), Phase::Loading { focus: FocusRequest::Skip, .. }));
        let generation = generation_of(&effect);

        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("a", EntryKind::File, None)],
        });

        assert_eq!(browser.focus(), &Focus::None, "the launch paints the listing without a focus");
        assert!(browser.selection().is_empty());
    }

    #[test]
    fn a_current_load_moves_to_ready() {
        let browser = started(vec![entry("a", EntryKind::File, None)]);

        assert!(matches!(browser.phase(), Phase::Ready { .. }));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert!(browser.selection().is_empty(), "a plain load focuses without selecting");
    }

    #[test]
    fn the_placeholder_stage_needs_the_current_generation() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);

        browser.transition(Event::LoadingPlaceholderShown { generation: generation - 1 });
        assert!(matches!(browser.phase(), Phase::Loading { stage: LoadingStage::Quiet, .. }));

        browser.transition(Event::LoadingPlaceholderShown { generation });
        assert!(matches!(browser.phase(), Phase::Loading { stage: LoadingStage::Placeholder, .. }));
    }

    #[test]
    fn stats_patch_by_path_and_keep_focus_and_selection() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("a") });
        let generation = browser.listing_generation();
        let update = |name: &str, size: u64| crate::fs::listing::StatUpdate {
            path: PathBuf::from(name),
            access: EntryAccess::Unknown,
            size: Some(size),
            modified: None,
            kind: None,
            executable: false,
        };

        browser.transition(Event::StatsLoaded {
            generation,
            updates: vec![update("b", 7), update("a", 3)],
            resort: false,
        });

        assert_eq!(browser.visible_entries()[0].size, Some(3), "the patch follows the path, not the index");
        assert_eq!(browser.visible_entries()[1].size, Some(7));
        assert_eq!(focused(&browser), PathBuf::from("a"), "focus stays");
        assert_eq!(browser.selection().len(), 1, "selection stays");
    }

    #[test]
    fn stats_patch_carries_the_executable_bit() {
        let mut browser = started(vec![entry("run", EntryKind::File, None)]);
        let generation = browser.listing_generation();

        browser.transition(Event::StatsLoaded {
            generation,
            updates: vec![crate::fs::listing::StatUpdate {
                path: PathBuf::from("run"),
                access: EntryAccess::Unknown,
                size: None,
                modified: None,
                kind: None,
                executable: true,
            }],
            resort: false,
        });

        assert!(browser.visible_entries()[0].executable, "an extensionless program keeps its icon");
    }

    #[test]
    fn a_resolved_link_kind_re_sorts_the_listing() {
        let mut browser = started(vec![
            entry("a.txt", EntryKind::File, None),
            entry("z-link", EntryKind::Symlink(SymlinkKind::Other), None),
        ]);
        let generation = browser.listing_generation();
        assert_eq!(browser.visible_entries()[1].name, OsString::from("z-link"), "unresolved, a link sorts as a file");

        browser.transition(Event::StatsLoaded {
            generation,
            updates: vec![crate::fs::listing::StatUpdate {
                path: PathBuf::from("z-link"),
                access: EntryAccess::Writable,
                size: None,
                modified: None,
                kind: Some(EntryKind::Symlink(SymlinkKind::Directory)),
                executable: false,
            }],
            resort: false,
        });

        assert_eq!(
            browser.visible_entries()[0].name,
            OsString::from("z-link"),
            "a link that resolves to a directory jumps the folder-first order"
        );
        assert_eq!(browser.visible_entries()[0].kind, EntryKind::Symlink(SymlinkKind::Directory));
    }

    #[test]
    fn stats_patch_carries_the_folder_access() {
        let mut browser =
            started(vec![entry("locked", EntryKind::Directory, None), entry("open", EntryKind::Directory, None)]);
        let generation = browser.listing_generation();
        let update = |name: &str, access: EntryAccess| crate::fs::listing::StatUpdate {
            path: PathBuf::from(name),
            access,
            size: None,
            modified: None,
            kind: None,
            executable: false,
        };

        browser.transition(Event::StatsLoaded {
            generation,
            updates: vec![update("locked", EntryAccess::ReadOnly), update("open", EntryAccess::Writable)],
            resort: false,
        });

        assert_eq!(browser.visible_entries()[0].access, EntryAccess::ReadOnly);
        assert_eq!(browser.visible_entries()[1].access, EntryAccess::Writable);
    }

    #[test]
    fn a_full_stats_pass_resorts_in_the_active_order() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::SetSort(SortMode::Size));
        let generation = browser.listing_generation();
        let update = |name: &str, size: u64| crate::fs::listing::StatUpdate {
            path: PathBuf::from(name),
            access: EntryAccess::Unknown,
            size: Some(size),
            modified: None,
            kind: None,
            executable: false,
        };

        browser.transition(Event::StatsLoaded {
            generation,
            updates: vec![update("a", 100), update("b", 2)],
            resort: true,
        });

        assert_eq!(paths(&browser), vec![PathBuf::from("a"), PathBuf::from("b")], "the larger file sorts first");
    }

    #[test]
    fn a_stale_stats_generation_changes_nothing() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let generation = browser.listing_generation();
        let update = crate::fs::listing::StatUpdate {
            path: PathBuf::from("a"),
            access: EntryAccess::Unknown,
            size: Some(3),
            modified: None,
            kind: None,
            executable: false,
        };

        browser.transition(Event::StatsLoaded { generation: generation - 1, updates: vec![update], resort: false });

        assert_eq!(browser.visible_entries()[0].size, None);
    }

    #[test]
    fn a_launch_selection_focuses_and_selects_the_file() {
        let (mut browser, effect) = Browser::start_with_selection(
            Location::Directory(PathBuf::from("/dir")),
            prefs(),
            Some(PathBuf::from("b")),
        );
        let generation = generation_of(&effect);

        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)],
        });

        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("b")));
    }

    #[test]
    fn stale_success_and_failure_are_ignored() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let before = browser.clone();

        assert_eq!(
            browser.transition(Event::ListingBatch { done: true, generation: 0, entries: Vec::new() }),
            Effect::None
        );
        assert_eq!(browser, before);
        let error = ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS };
        assert_eq!(browser.transition(Event::ListingFailed { generation: 0, error }), Effect::None);
        assert_eq!(browser, before);
    }

    #[test]
    fn a_current_failure_enters_failed() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        let error = ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS };

        browser.transition(Event::ListingFailed { generation, error: error.clone() });

        assert_eq!(browser.phase(), &Phase::Failed { error });
    }

    #[test]
    fn navigation_clears_selection_and_requests_a_load() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::ToggleSelection);

        let effect = browser.transition(Event::Navigate {
            location: Location::Directory(PathBuf::from("/other")),
            selected: Some(PathBuf::from("b")),
        });

        assert!(browser.selection().is_empty());
        assert!(
            matches!(browser.phase(), Phase::Loading { focus: FocusRequest::Path(path), .. } if path.as_os_str() == "b")
        );
        assert_eq!(generation_of(&effect), 2);
    }

    #[test]
    fn an_unfocused_navigation_leaves_no_focus_highlight() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let effect =
            browser.transition(Event::NavigateUnfocused { location: Location::Directory(PathBuf::from("/other")) });

        assert!(matches!(browser.phase(), Phase::Loading { focus: FocusRequest::Skip, .. }));
        let generation = generation_of(&effect);
        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("b", EntryKind::File, None)],
        });

        assert_eq!(browser.focus(), &Focus::None, "no entry is focused");
        assert!(browser.selection().is_empty());
        assert_eq!(browser.visible_entries().len(), 1, "the listing still shows every entry");
    }

    #[test]
    fn refresh_keeps_focus_and_selection_by_path() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::MoveFocus(FocusMove::Next));
        let generation = generation_of(&browser.transition(Event::Refresh));

        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)],
        });

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("b"), anchor: None });
        assert!(browser.selection().contains(&PathBuf::from("b")));
    }

    #[test]
    fn removed_paths_are_dropped_from_focus_and_selection() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::SelectAll);
        let generation = generation_of(&browser.transition(Event::Refresh));

        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("a", EntryKind::File, None)],
        });

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert_eq!(browser.selection().len(), 1);
    }

    #[test]
    fn a_selection_waits_for_the_refreshed_listing() {
        let mut browser =
            started(vec![entry("a.txt", EntryKind::File, None), entry("a (copy).txt", EntryKind::File, None)]);
        let generation = generation_of(&browser.transition(Event::Refresh));
        assert_eq!(browser.transition(Event::SetSelection(vec![PathBuf::from("a (copy).txt")])), Effect::None);
        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("a.txt", EntryKind::File, None), entry("a (copy).txt", EntryKind::File, None)],
        });

        assert_eq!(focused(&browser), PathBuf::from("a (copy).txt"), "the copy is focused after the refresh");
        assert_eq!(browser.selection().iter().cloned().collect::<Vec<_>>(), vec![PathBuf::from("a (copy).txt")]);
    }

    #[test]
    fn a_move_selection_applies_the_destination() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None)]);
        let generation = generation_of(&browser.transition(Event::Refresh));
        browser.transition(Event::SetSelection(vec![PathBuf::from("other/a.txt")]));
        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("other/a.txt", EntryKind::File, None)],
        });

        assert!(browser.selection().contains(&PathBuf::from("other/a.txt")));
        assert_eq!(focused(&browser), PathBuf::from("other/a.txt"));
    }

    #[test]
    fn a_cancelled_batch_selects_only_its_survivors() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None), entry("b.txt", EntryKind::File, None)]);
        let generation = generation_of(&browser.transition(Event::Refresh));
        browser.transition(Event::SetSelection(vec![PathBuf::from("a.txt")]));
        browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("a.txt", EntryKind::File, None), entry("b.txt", EntryKind::File, None)],
        });

        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("a.txt")));
    }

    #[test]
    fn a_pending_filter_rearms_after_the_listing_lands() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let effect = browser.transition(Event::ListingBatch {
            done: true,
            generation,
            entries: vec![entry("cat.txt", EntryKind::File, None)],
        });
        assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the pending filter is re-armed");
    }

    #[test]
    fn a_refresh_during_a_pending_or_ranking_filter_rearms_it() {
        for ranking in [false, true] {
            let mut browser = started(vec![entry("cat.txt", EntryKind::File, None)]);
            browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
            let search = browser.search_generation();
            if ranking {
                assert!(matches!(
                    browser.transition(Event::SearchDue { generation: search }),
                    Effect::RankFilter { .. }
                ));
            }
            let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
                panic!("a refresh loads");
            };
            assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Pending)));
            let effect = browser.transition(Event::ListingBatch {
                done: true,
                generation,
                entries: vec![entry("cat.txt", EntryKind::File, None)],
            });
            assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the filter re-arms after reload ({ranking})");
        }
    }

    #[test]
    fn a_failed_refresh_keeps_the_last_listing_focus_and_selection() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("b") });
        let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
            panic!("a refresh loads");
        };
        assert!(matches!(
            browser.transition(Event::ListingFailed {
                generation,
                error: ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS },
            }),
            Effect::Error(_) | Effect::ErrorThen { .. }
        ));
        assert_eq!(paths(&browser), vec![PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert!(matches!(browser.phase(), Phase::Ready { .. }));
    }

    #[test]
    fn a_failed_refresh_while_a_filter_ranks_keeps_ready_and_rearms_it() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None), entry("b.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let search = browser.search_generation();
        assert!(matches!(browser.transition(Event::SearchDue { generation: search }), Effect::RankFilter { .. }));
        let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
            panic!("a refresh loads");
        };

        let effect = browser.transition(Event::ListingFailed {
            generation,
            error: ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS },
        });

        assert!(matches!(effect, Effect::ErrorThen { then, .. } if matches!(*then, Effect::ScheduleSearch { .. })));
        assert!(matches!(browser.phase(), Phase::Ready { .. }), "the previous ready listing stays");
        assert_eq!(paths(&browser), vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")]);
    }

    #[test]
    fn a_second_navigation_does_not_snapshot_its_loading_phase() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None)]);
        let first = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/one")), selected: None });
        assert!(matches!(first, Effect::Load { .. }));
        let Effect::Load { generation, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/two")), selected: None })
        else {
            panic!("the second navigation loads");
        };

        let _ = browser.transition(Event::ListingFailed {
            generation,
            error: ListingError::Open { path: PathBuf::from("/two"), source: Errno::NOENT },
        });

        assert_eq!(browser.location(), &Location::Directory(PathBuf::from("/dir")));
        assert!(matches!(browser.phase(), Phase::Ready { .. }));
        assert_eq!(paths(&browser), vec![PathBuf::from("a.txt")]);
    }

    #[test]
    fn a_refresh_during_the_first_load_fails_instead_of_spinning() {
        let (mut browser, first) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let Effect::Load { .. } = first else { panic!("the start loads") };
        let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
            panic!("the refresh loads");
        };
        assert!(matches!(browser.phase(), Phase::Loading { .. }));
        let effect = browser.transition(Event::ListingFailed {
            generation,
            error: ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS },
        });
        assert!(matches!(effect, Effect::Error(_) | Effect::ErrorThen { .. }), "effect = {effect:?}");
        assert!(matches!(browser.phase(), Phase::Failed { .. }), "phase = {:?}", browser.phase());
    }

    #[test]
    fn a_failed_navigation_restores_the_previous_location() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("a") });
        let Effect::Load { generation, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/missing")), selected: None })
        else {
            panic!("navigation loads");
        };
        assert!(matches!(
            browser.transition(Event::ListingFailed {
                generation,
                error: ListingError::Open { path: PathBuf::from("/missing"), source: Errno::NOENT },
            }),
            Effect::Error(_) | Effect::ErrorThen { .. }
        ));
        assert_eq!(browser.location(), &Location::Directory(PathBuf::from("/dir")));
        assert_eq!(paths(&browser), vec![PathBuf::from("a")]);
        assert_eq!(focused(&browser), PathBuf::from("a"));
    }

    #[test]
    fn a_virtual_location_never_uses_a_recursive_scope() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::Navigate { location: Location::Recent, selected: None });
        browser.transition(Event::ListingBatch {
            done: true,
            generation: browser.generation,
            entries: vec![entry("a", EntryKind::File, None)],
        });

        let effect = browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });

        assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the virtual filter ranks on a worker");
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Pending)));
    }

    fn first_batch(generation: u64, entries: Vec<Entry>) -> Event {
        Event::ListingBatch { generation, entries, done: false }
    }

    #[test]
    fn the_first_batch_applies_the_focus_request() {
        let (mut browser, effect) = Browser::start_with_selection(
            Location::Directory(PathBuf::from("/dir")),
            prefs(),
            Some(PathBuf::from("b")),
        );
        let generation = generation_of(&effect);

        browser.transition(first_batch(
            generation,
            vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)],
        ));

        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("b")));
    }

    #[test]
    fn a_later_batch_keeps_the_users_focus() {
        let (mut browser, effect) = Browser::start_with_selection(
            Location::Directory(PathBuf::from("/dir")),
            prefs(),
            Some(PathBuf::from("b")),
        );
        let generation = generation_of(&effect);
        browser.transition(first_batch(
            generation,
            vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)],
        ));
        browser.transition(Event::MoveFocus(FocusMove::Previous));
        assert_eq!(focused(&browser), PathBuf::from("a"));

        browser.transition(first_batch(generation, vec![entry("c", EntryKind::File, None)]));

        assert_eq!(focused(&browser), PathBuf::from("a"), "the user's focus survives a later page");
        assert!(browser.selection().contains(&PathBuf::from("a")));
    }

    #[test]
    fn a_later_batch_applies_a_launch_selection_when_it_arrives() {
        let (mut browser, effect) = Browser::start_with_selection(
            Location::Directory(PathBuf::from("/dir")),
            prefs(),
            Some(PathBuf::from("b")),
        );
        let generation = generation_of(&effect);
        browser.transition(first_batch(generation, vec![entry("a", EntryKind::File, None)]));
        assert_eq!(browser.focus(), &Focus::None, "b has not arrived yet");

        browser.transition(first_batch(generation, vec![entry("b", EntryKind::File, None)]));

        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert_eq!(browser.selection().iter().cloned().collect::<Vec<_>>(), vec![PathBuf::from("b")]);
    }

    #[test]
    fn a_later_batch_applies_a_streamed_history_selection() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let Effect::Load { generation, .. } = browser.transition(Event::Navigate {
            location: Location::Directory(PathBuf::from("/dir")),
            selected: Some(PathBuf::from("c")),
        }) else {
            panic!("navigation loads");
        };
        browser.transition(first_batch(generation, vec![entry("b", EntryKind::File, None)]));
        assert_eq!(browser.focus(), &Focus::None);

        browser.transition(first_batch(generation, vec![entry("c", EntryKind::File, None)]));

        assert_eq!(focused(&browser), PathBuf::from("c"), "the history target focuses when it lands");
        assert!(browser.selection().is_empty(), "a history focus does not select");
    }

    #[test]
    fn entries_stay_sorted_across_batches() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);

        browser.transition(first_batch(
            generation,
            vec![entry("b", EntryKind::File, None), entry("a", EntryKind::File, None)],
        ));
        assert_eq!(paths(&browser), vec![PathBuf::from("a"), PathBuf::from("b")]);

        browser.transition(first_batch(generation, vec![entry("c", EntryKind::File, None)]));
        assert_eq!(paths(&browser), vec![PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("c")]);
    }

    #[test]
    fn a_later_page_merges_into_the_sorted_listing() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);

        browser.transition(first_batch(
            generation,
            vec![entry("a", EntryKind::File, None), entry("c", EntryKind::File, None)],
        ));
        browser.transition(first_batch(
            generation,
            vec![entry("d", EntryKind::File, None), entry("b", EntryKind::File, None)],
        ));

        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("c"), PathBuf::from("d")],
            "an interleaved page lands in order without a full re-sort"
        );
    }

    #[test]
    fn a_type_sort_stays_ordered_across_batches_with_folders_first() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(Event::SetSort(SortMode::Type));

        browser.transition(first_batch(
            generation,
            vec![entry("z.txt", EntryKind::File, None), entry("dir", EntryKind::Directory, None)],
        ));
        assert_eq!(paths(&browser), vec![PathBuf::from("dir"), PathBuf::from("z.txt")]);

        browser.transition(first_batch(
            generation,
            vec![entry("a.rs", EntryKind::File, None), entry("b.txt", EntryKind::File, None)],
        ));
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("dir"), PathBuf::from("a.rs"), PathBuf::from("b.txt"), PathBuf::from("z.txt")]
        );
    }

    #[test]
    fn a_selection_survives_until_done_and_is_pruned_then() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("a") });
        let generation = generation_of(&browser.transition(Event::Refresh));

        browser.transition(first_batch(generation, vec![entry("b", EntryKind::File, None)]));
        assert!(
            browser.selection().contains(&PathBuf::from("a")),
            "a selected path that has not arrived yet survives an intermediate page"
        );

        browser.transition(Event::ListingBatch {
            generation,
            entries: vec![entry("b", EntryKind::File, None)],
            done: true,
        });
        assert!(browser.selection().is_empty(), "the final settle prunes it");
    }

    #[test]
    fn a_stale_batch_changes_nothing() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        let before = browser.clone();

        browser.transition(first_batch(generation - 1, vec![entry("a", EntryKind::File, None)]));

        assert_eq!(browser, before);
    }

    #[test]
    fn a_batch_after_done_changes_nothing() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let generation = browser.listing_generation();
        let before = browser.clone();

        browser.transition(first_batch(generation, vec![entry("b", EntryKind::File, None)]));

        assert_eq!(browser, before, "the stream is closed");
    }

    #[test]
    fn an_empty_batch_does_not_close_the_stream() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(first_batch(generation, vec![entry("a", EntryKind::File, None)]));

        browser.transition(first_batch(generation, Vec::new()));

        assert!(matches!(browser.phase(), Phase::Streaming { .. }));
        assert_eq!(paths(&browser), vec![PathBuf::from("a")]);
    }

    #[test]
    fn a_mid_stream_failure_keeps_the_entries_and_toasts() {
        let mut browser = started(vec![entry("old", EntryKind::File, None)]);
        let Effect::Load { generation, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/new")), selected: None })
        else {
            panic!("navigation loads");
        };
        browser.transition(first_batch(generation, vec![entry("partial", EntryKind::File, None)]));
        browser.transition(Event::Click { path: PathBuf::from("partial") });

        let effect = browser.transition(Event::ListingFailed { generation, error: open_error() });

        assert!(matches!(effect, Effect::Error(_) | Effect::ErrorThen { .. }), "effect = {effect:?}");
        assert!(matches!(browser.phase(), Phase::Ready { .. }), "the failed stream is closed, not left open");
        assert!(browser.rollback.is_none(), "a settled stream has no rollback left to restore");
        assert_eq!(browser.location(), &Location::Directory(PathBuf::from("/new")), "no rollback restore");
        assert_eq!(paths(&browser), vec![PathBuf::from("partial")]);
        assert_eq!(focused(&browser), PathBuf::from("partial"), "focus is not cleared");
        assert!(browser.selection().contains(&PathBuf::from("partial")), "selection is not cleared");
    }

    #[test]
    fn a_mid_stream_failure_settles_the_pending_selection_and_filter() {
        let mut browser = started(vec![entry("old", EntryKind::File, None)]);
        let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
            panic!("a refresh loads");
        };
        browser.transition(first_batch(generation, vec![entry("partial", EntryKind::File, None)]));
        browser.transition(Event::SetSelection(vec![PathBuf::from("partial")]));
        browser.transition(Event::OpenSearch { query: "partial".to_owned(), recursive: false });

        let effect = browser.transition(Event::ListingFailed { generation, error: open_error() });

        assert!(
            matches!(&effect, Effect::ErrorThen { then, .. } if matches!(**then, Effect::ScheduleSearch { .. })),
            "the pending filter is re-armed: {effect:?}"
        );
        assert!(browser.selection().contains(&PathBuf::from("partial")), "the pending selection applies");
        assert_eq!(focused(&browser), PathBuf::from("partial"));
    }

    #[test]
    fn a_pre_entry_failure_restores_the_rollback() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
            panic!("a refresh loads");
        };

        let effect = browser.transition(Event::ListingFailed { generation, error: open_error() });

        assert!(matches!(effect, Effect::Error(_)), "effect = {effect:?}");
        assert!(matches!(browser.phase(), Phase::Ready { .. }));
        assert_eq!(paths(&browser), vec![PathBuf::from("a")]);
    }

    #[test]
    fn a_done_with_no_entries_is_an_empty_ready() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);

        browser.transition(Event::ListingBatch { generation, entries: Vec::new(), done: true });

        assert!(matches!(browser.phase(), Phase::Ready { entries } if entries.is_empty()));
        assert_eq!(browser.visible_entries(), Vec::<&Entry>::new());
        assert_eq!(browser.focus(), &Focus::None);
    }

    #[test]
    fn visible_and_ready_entries_see_a_stream() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);

        browser.transition(first_batch(
            generation,
            vec![entry("visible", EntryKind::File, None), entry(".hidden", EntryKind::File, None)],
        ));

        assert_eq!(browser.ready_entries().len(), 2);
        assert_eq!(browser.visible_entries().len(), 1, "hidden filtering applies to a stream");
        browser.transition(Event::ToggleHiddenFiles);
        assert_eq!(browser.visible_entries().len(), 2);
    }

    #[test]
    fn a_rollback_restores_the_stream_generation() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let first = generation_of(&effect);
        browser.transition(first_batch(first, vec![entry("a", EntryKind::File, None)]));
        assert!(matches!(browser.phase(), Phase::Streaming { .. }));

        let Effect::Load { generation: second, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/other")), selected: None })
        else {
            panic!("navigation loads");
        };
        browser.transition(Event::ListingFailed {
            generation: second,
            error: ListingError::Open { path: PathBuf::from("/other"), source: Errno::ACCESS },
        });

        assert_eq!(browser.listing_generation(), first, "the restored stream keeps its generation");
        assert!(matches!(browser.phase(), Phase::Streaming { .. }));
        browser.transition(Event::ListingBatch {
            generation: first,
            entries: vec![entry("b", EntryKind::File, None)],
            done: true,
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("a"), PathBuf::from("b")]);
    }

    #[test]
    fn a_navigation_during_a_stream_does_not_snapshot_it_over_the_rollback() {
        let mut browser = started(vec![entry("old", EntryKind::File, None)]);
        let Effect::Load { generation, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/one")), selected: None })
        else {
            panic!("navigation loads");
        };
        browser.transition(first_batch(generation, vec![entry("partial", EntryKind::File, None)]));

        let Effect::Load { generation, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/two")), selected: None })
        else {
            panic!("the second navigation loads");
        };
        let _ = browser.transition(Event::ListingFailed { generation, error: open_error() });

        assert_eq!(browser.location(), &Location::Directory(PathBuf::from("/dir")));
        assert_eq!(paths(&browser), vec![PathBuf::from("old")], "the complete rollback wins over the partial");
    }

    #[test]
    fn a_navigation_during_a_launch_stream_falls_back_to_the_partial() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(first_batch(generation, vec![entry("partial", EntryKind::File, None)]));

        let Effect::Load { generation, .. } = browser
            .transition(Event::Navigate { location: Location::Directory(PathBuf::from("/other")), selected: None })
        else {
            panic!("navigation loads");
        };
        let _ = browser.transition(Event::ListingFailed { generation, error: open_error() });

        assert_eq!(browser.location(), &Location::Directory(PathBuf::from("/dir")));
        assert!(matches!(browser.phase(), Phase::Streaming { .. }), "a partial listing is a fallback when none exists");
        assert_eq!(paths(&browser), vec![PathBuf::from("partial")]);
    }

    #[test]
    fn a_refresh_streams_pages_before_done() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else {
            panic!("a refresh loads");
        };
        assert!(matches!(browser.phase(), Phase::Loading { .. }), "the new read owns the phase");

        browser.transition(first_batch(generation, vec![entry("b", EntryKind::File, None)]));

        assert!(matches!(browser.phase(), Phase::Streaming { .. }));
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("b")],
            "the first page replaces the old listing instead of appending to it"
        );
    }

    #[test]
    fn a_batch_after_failure_changes_nothing() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(Event::ListingFailed { generation, error: open_error() });
        let before = browser.clone();

        browser.transition(first_batch(generation, vec![entry("a", EntryKind::File, None)]));

        assert_eq!(browser, before, "a failed read stays failed");
    }

    #[test]
    fn stats_patch_a_streaming_listing() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(first_batch(generation, vec![entry("a", EntryKind::File, None)]));
        let update = crate::fs::listing::StatUpdate {
            path: PathBuf::from("a"),
            access: EntryAccess::Unknown,
            size: Some(5),
            modified: None,
            kind: None,
            executable: false,
        };

        browser.transition(Event::StatsLoaded { generation, updates: vec![update], resort: false });

        assert_eq!(browser.ready_entries()[0].size, Some(5), "a page already received can still be patched");
        assert!(matches!(browser.phase(), Phase::Streaming { .. }));
    }
}
