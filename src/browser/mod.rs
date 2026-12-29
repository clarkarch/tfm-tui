//! Pure browser state for one directory.
//!
//! The browser owns location, listing phase, focus, selection, view mode, and
//! plain preferences. It imports no filesystem or `OpenTUI` code and returns
//! typed effects for the runtime to apply.
//!
//! ## States
//!
//! - `Loading` waits for a directory read with a focus request. Its stage stays
//!   `Quiet` until the configured delay elapses, then becomes `Placeholder`.
//! - `Streaming` holds the pages that have arrived so far, still sorted. Its
//!   first page applies the focus request; later pages never move the focus.
//! - `Ready` holds the sorted entries, hidden ones included.
//! - `Failed` holds a typed listing error.
//! - `Search::Closed` shows the plain listing.
//! - `Search::Open` owns one query and one scope. A `Filter` scope ranks the
//!   open folder; a `Recursive` scope walks the subtree through `Pending`,
//!   `Walking`, `Ready`, or `Failed`.
//!
//! ## Events
//!
//! Workspace events navigate (with or without a focus target), refresh, move
//! focus, change selection, open the focused entry, toggle hidden files,
//! switch views, sort, and zoom. Search
//! events open, replace, close, schedule, stream, load, and activate the query. Listing
//! events append one batch of a matching generation, reveal the placeholder,
//! fail a read, and patch window stats by path.
//!
//! ## Invariants
//!
//! - The focused path names a visible entry when the phase owns entries.
//! - Every selected path names a visible entry, except while a stream is still
//!   arriving: the selection is pruned only when it closes.
//! - A batch of an older generation, or one that arrives after the stream
//!   closed or failed, changes nothing.
//! - Only the first batch applies the focus request; a later batch keeps a
//!   visible focused path and otherwise leaves no focus. It never selects
//!   another entry.
//! - Entries stay sorted with the active preferences after every batch.
//! - A failure after content keeps the partial listing and settles it like a
//!   final page; a failure with no content restores the rollback.
//! - Arrow moves select the focused entry and re-anchor the range origin.
//! - Range moves keep the anchor and select the range from it to the focus.
//! - The generation matches the newest load request; stale results change nothing.
//! - Navigation never keeps a selection from another directory.
//! - An empty-area click leaves no selection and no focus highlight.
//! - An unfocused navigation leaves no focus highlight, since its own cursor
//!   keeps the keyboard elsewhere.
//! - Hidden-file, sort, and refresh changes keep focus and selection by path.
//! - One owner applies every transition.
//! - Search never mutates the listing phase; recursive hits live in the search.
//! - A search result from an older search generation changes nothing.
//! - A hit batch appends in rank order, keeps the cap, and never steals a
//!   visible focus; one that arrives after `Ready` changes nothing.
//! - Opening, replacing, and settling a search keep the focused path visible,
//!   or select the first match, or leave no focus.
//! - A new query and a close both bump the search generation and cancel work.
//! - An empty query shows the full listing but stays open.
//! - Ranking is directories first, then the match rank, then the active sort.
//! - Highlight ranges are exactly the ranges the matcher used.

mod archive;
pub mod geometry;
pub mod history;
mod listing;
mod model;
mod search;
mod selection;
mod sort;

pub use model::*;
pub use sort::rank_filtered;
pub(crate) use sort::{compare_entries, compare_search_hits, sort_entries};

use crate::browser::geometry::display_name;
use crate::browser::listing::Rollback;
use crate::fs::listing::{Entry, EntryKind, SymlinkKind};
use crate::fs::location::Location;
use crate::fs::search::{SearchHit, SearchOutcome, match_name};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The complete mutable browser state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    location: Location,
    phase: Phase,
    focus: Focus,
    selection: BTreeSet<PathBuf>,
    generation: u64,
    preferences: Preferences,
    search: Search,
    search_generation: u64,
    visible: VisibleSet,
    /// The last good location and projection kept for a failed load.
    rollback: Option<Rollback>,
    /// A selection that arrived before its refreshed listing was ready.
    pending_selection: Option<Vec<PathBuf>>,
}

impl Browser {
    /// Start browsing a directory with no focused or selected entry.
    ///
    /// A launch still paints the listing, but nothing is focused until the
    /// first move, so no file looks chosen before the user touched one.
    #[must_use]
    pub fn start(location: Location, preferences: Preferences) -> (Self, Effect) {
        Self::start_with_selection(location, preferences, None)
    }

    /// Start browsing a directory and focus and select one entry.
    #[must_use]
    pub fn start_with_selection(
        location: Location,
        preferences: Preferences,
        selected: Option<PathBuf>,
    ) -> (Self, Effect) {
        let focus = selected.map_or(FocusRequest::Skip, FocusRequest::PathAndSelect);
        let generation = 1;
        let browser = Self {
            location,
            phase: Phase::Loading { focus, stage: LoadingStage::Quiet },
            focus: Focus::None,
            selection: BTreeSet::new(),
            generation,
            preferences,
            search: Search::Closed,
            search_generation: 0,
            visible: VisibleSet::All,
            rollback: None,
            pending_selection: None,
        };
        let effect = Effect::Load { location: browser.location.clone(), generation };
        (browser, effect)
    }

    /// Apply one event and return the effect to run.
    pub fn transition(&mut self, event: Event) -> Effect {
        match event {
            Event::Navigate { location, selected } => {
                let focus = selected.as_ref().map_or(FocusRequest::Skip, |path| FocusRequest::Path(path.clone()));
                self.navigate(location, focus)
            }
            Event::NavigateUnfocused { location } => self.navigate(location, FocusRequest::Skip),
            Event::ListingBatch { generation, entries, done } => self.listing_batch(generation, entries, done),
            Event::ListingFailed { generation, error } => self.listing_failed(generation, error),
            Event::LoadingPlaceholderShown { generation } => self.loading_placeholder_shown(generation),
            Event::StatsLoaded { generation, updates, resort } => self.stats_loaded(generation, &updates, resort),
            Event::MoveFocus(move_) => self.move_focus(move_, false),
            Event::FocusFirst => {
                self.restore_focus(FocusRequest::First);
                Effect::None
            }
            Event::SetSelection(paths) => self.set_selection(paths),
            Event::ExtendFocus(move_) => self.move_focus(move_, true),
            Event::Click { path } => self.click(path),
            Event::FocusAt { path } => self.focus_at(path),
            Event::ContextClick { path } => self.context_click(path),
            Event::ToggleAt { path } => self.toggle_at(path),
            Event::RangeTo { path } => self.range_to(path),
            Event::ToggleSelection => self.toggle_selection(),
            Event::SelectAll => self.select_all(),
            Event::InvertSelection => self.invert_selection(),
            Event::ClearSelection => self.clear_selection(),
            Event::EmptyAreaClick => self.empty_area_click(),
            Event::OpenFocused => self.open_focused(),
            Event::GoToParent => self.go_to_parent(),
            Event::Refresh => self.refresh(),
            Event::ToggleHiddenFiles => self.toggle_hidden_files(),
            Event::ToggleView => self.toggle_view(),
            Event::SetView(view) => {
                self.preferences.view = view;
                Effect::None
            }
            Event::ResetPreferences(preferences, focus_first) => self.reset_preferences(preferences, focus_first),
            Event::SetSort(mode) => self.set_sort(mode),
            Event::ReverseSort => self.reverse_sort(),
            Event::ZoomIn => self.zoom(1),
            Event::ZoomOut => self.zoom(-1),
            Event::OpenSearch { query, recursive } => self.open_search(query, recursive),
            Event::ReplaceSearch { query, recursive } => self.replace_search(query, recursive),
            Event::SearchDue { generation } => self.search_due(generation),
            Event::FilterRanked { generation, listing_generation, paths } => {
                self.filter_ranked(generation, listing_generation, &paths)
            }
            Event::SearchBatch { generation, hits, visited } => self.search_batch(generation, hits, visited),
            Event::SearchLoaded { generation, outcome } => self.search_loaded(generation, outcome),
            Event::CloseSearch => self.close_search(),
            Event::ActivateSearch => self.activate_search(),
        }
    }

    /// The current directory.
    #[must_use]
    pub const fn location(&self) -> &Location {
        &self.location
    }

    /// The current phase.
    #[must_use]
    pub const fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The newest listing generation. Stale work is stamped against it.
    #[must_use]
    pub const fn listing_generation(&self) -> u64 {
        self.generation
    }

    /// The focused entry.
    #[must_use]
    pub const fn focus(&self) -> &Focus {
        &self.focus
    }

    /// The selected paths.
    #[must_use]
    pub const fn selection(&self) -> &BTreeSet<PathBuf> {
        &self.selection
    }

    /// The current preferences.
    #[must_use]
    pub const fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    /// The current search state.
    #[must_use]
    pub const fn search(&self) -> &Search {
        &self.search
    }

    /// The newest search generation.
    #[must_use]
    pub const fn search_generation(&self) -> u64 {
        self.search_generation
    }

    /// The open query, when one is open.
    #[must_use]
    pub fn query(&self) -> Option<&str> {
        match &self.search {
            Search::Open { query, .. } => Some(query),
            Search::Closed => None,
        }
    }

    /// Whether a non-empty search is open.
    #[must_use]
    pub fn searching(&self) -> bool {
        self.query().is_some_and(|query| !query.is_empty())
    }

    /// The tint ranges the matcher used for one entry under the open query.
    #[must_use]
    pub fn match_ranges(&self, entry: &Entry) -> Option<Vec<Range<usize>>> {
        let query = self.query().filter(|query| !query.is_empty())?;
        match_name(&display_name(&entry.name), query).map(|rank| rank.ranges)
    }

    /// The shared listing entries, when a stream or a ready listing owns some.
    #[must_use]
    pub fn ready_snapshot(&self) -> Option<std::sync::Arc<[Entry]>> {
        match &self.phase {
            Phase::Streaming { entries, .. } | Phase::Ready { entries } => Some(std::sync::Arc::clone(entries)),
            Phase::Loading { .. } | Phase::Failed { .. } => None,
        }
    }

    /// The entries a phase owns, hidden ones included.
    ///
    /// `Streaming` and `Ready` are the only phases that own entries, so every
    /// accessor and projection goes through this one match.
    fn entries(&self) -> &[Entry] {
        match &self.phase {
            Phase::Streaming { entries, .. } | Phase::Ready { entries } => entries,
            Phase::Loading { .. } | Phase::Failed { .. } => &[],
        }
    }

    /// Whether the current phase owns a listing.
    fn has_entries(&self) -> bool {
        matches!(self.phase, Phase::Streaming { .. } | Phase::Ready { .. })
    }

    /// The entries that are currently visible, in display order.
    #[must_use]
    pub fn visible_entries(&self) -> Vec<&Entry> {
        if !self.has_entries() {
            return Vec::new();
        }
        let entries = self.entries();
        match &self.visible {
            VisibleSet::All => {
                entries.iter().filter(|entry| self.preferences.show_hidden || !is_hidden(entry)).collect()
            }
            VisibleSet::Filtered(indices) => indices.iter().filter_map(|index| entries.get(*index)).collect(),
            VisibleSet::Hits => match &self.search {
                Search::Open {
                    scope: SearchScope::Recursive(SearchPhase::Walking { hits, .. } | SearchPhase::Ready { hits }),
                    ..
                } => hits.iter().map(|hit| &hit.entry).collect(),
                Search::Closed | Search::Open { .. } => Vec::new(),
            },
            VisibleSet::FrozenHits(hits) => hits.iter().map(|hit| &hit.entry).collect(),
        }
    }

    /// The visible entry at `index`, without projecting the whole listing.
    #[must_use]
    pub fn visible_get(&self, index: usize) -> Option<&Entry> {
        if !self.has_entries() {
            return None;
        }
        let entries = self.entries();
        match &self.visible {
            VisibleSet::All => {
                entries.iter().filter(|entry| self.preferences.show_hidden || !is_hidden(entry)).nth(index)
            }
            VisibleSet::Filtered(indices) => indices.get(index).and_then(|at| entries.get(*at)),
            VisibleSet::Hits => match &self.search {
                Search::Open {
                    scope: SearchScope::Recursive(SearchPhase::Walking { hits, .. } | SearchPhase::Ready { hits }),
                    ..
                } => hits.get(index).map(|hit| &hit.entry),
                Search::Closed | Search::Open { .. } => None,
            },
            VisibleSet::FrozenHits(hits) => hits.get(index).map(|hit| &hit.entry),
        }
    }

    /// The visible entry count, without projecting the listing.
    #[must_use]
    pub fn visible_len(&self) -> usize {
        if !self.has_entries() {
            return 0;
        }
        match &self.visible {
            VisibleSet::All => {
                self.entries().iter().filter(|entry| self.preferences.show_hidden || !is_hidden(entry)).count()
            }
            VisibleSet::Filtered(indices) => indices.len(),
            VisibleSet::Hits => match &self.search {
                Search::Open {
                    scope: SearchScope::Recursive(SearchPhase::Walking { hits, .. } | SearchPhase::Ready { hits }),
                    ..
                } => hits.len(),
                Search::Closed | Search::Open { .. } => 0,
            },
            VisibleSet::FrozenHits(hits) => hits.len(),
        }
    }

    /// The hidden entry count in the listing, regardless of the filter.
    ///
    /// The status bar uses this beside `visible_entries`; showing dotfiles
    /// does not change the count.
    #[must_use]
    pub fn hidden_entry_count(&self) -> usize {
        self.entries().iter().filter(|entry| is_hidden(entry)).count()
    }

    /// Rebuild the visible projection after a phase, query, or preference
    /// change. One owner keeps the cheap `visible_entries` read a projection.
    fn rebuild_visible(&mut self) {
        if !self.has_entries() {
            if !matches!(self.visible, VisibleSet::FrozenHits(_)) {
                self.visible = VisibleSet::All;
            }
            return;
        }
        let phase_entries = self.entries();
        let visible = match &self.search {
            Search::Closed => VisibleSet::All,
            Search::Open { query, .. } if query.is_empty() => VisibleSet::All,
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { hits, .. }), .. }
                if hits.is_empty() =>
            {
                self.visible.clone()
            }
            Search::Open {
                scope: SearchScope::Recursive(SearchPhase::Walking { .. } | SearchPhase::Ready { .. }),
                ..
            } => VisibleSet::Hits,
            Search::Open { scope: SearchScope::Recursive(_), .. } => {
                // A pending or failed rebuild keeps the previous hits visible
                // instead of ranking inline on the event thread.
                self.visible.clone()
            }
            Search::Open { scope: SearchScope::Filter(FilterPhase::Pending | FilterPhase::Ranking { .. }), .. } => {
                // The worker ranks in the background; the old pane stays until
                // the settle.
                self.visible.clone()
            }
            Search::Open { query, .. } => VisibleSet::Filtered(rank_filtered(phase_entries, query, self.preferences)),
        };
        self.visible = visible;
    }

    /// Freeze the previous recursive hits while the scope leaves `Walking` or
    /// `Ready`. A pending or walking rebuild keeps them visible instead of
    /// resolving `Hits` against a phase that no longer has any.
    ///
    /// The hits carry their own entries, so nested hits outside the open
    /// folder are preserved rather than looked up in the folder listing. A
    /// walking search with no hits yet falls back to the full listing instead
    /// of an empty pane.
    fn freeze_hits(&mut self) {
        let (hits, walking) = match &self.search {
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { hits, .. }), .. } => (hits, true),
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Ready { hits }), .. } => (hits, false),
            _ => return,
        };
        self.visible = if walking && hits.is_empty() { VisibleSet::All } else { VisibleSet::FrozenHits(hits.clone()) };
    }

    /// Every entry the listing owns, hidden ones included.
    #[must_use]
    pub fn ready_entries(&self) -> &[Entry] {
        self.entries()
    }

    /// Capture the paths currently shown by a filtered projection, so a
    /// re-sort or a merged page can remap its indices instead of pointing them
    /// at different entries.
    pub(super) fn filtered_paths(&self) -> Option<Vec<PathBuf>> {
        let VisibleSet::Filtered(indices) = &self.visible else {
            return None;
        };
        let entries = match &self.phase {
            Phase::Streaming { entries, .. } | Phase::Ready { entries } => entries.as_ref(),
            Phase::Loading { .. } => match self.rollback.as_ref().map(|rollback| &rollback.phase) {
                Some(Phase::Streaming { entries, .. } | Phase::Ready { entries }) => entries.as_ref(),
                _ => return Some(Vec::new()),
            },
            Phase::Failed { .. } => return Some(Vec::new()),
        };
        Some(indices.iter().filter_map(|index| entries.get(*index)).map(|entry| entry.path.clone()).collect())
    }

    /// Re-point one filtered projection at the same paths after entries moved.
    pub(super) fn restore_filtered_paths(&mut self, paths: Option<Vec<PathBuf>>) {
        let Some(paths) = paths else {
            return;
        };
        if !self.has_entries() {
            return;
        }
        let indices = {
            let entries = self.entries();
            let index: std::collections::HashMap<&Path, usize> =
                entries.iter().enumerate().map(|(index, entry)| (entry.path.as_path(), index)).collect();
            paths.iter().filter_map(|path| index.get(path.as_path()).copied()).collect()
        };
        self.visible = VisibleSet::Filtered(indices);
    }

    fn open_focused(&mut self) -> Effect {
        let Some(path) = self.focused_path() else {
            return Effect::None;
        };
        let kind = self.visible_entries().iter().find(|entry| entry.path == path).map(|entry| entry.kind);
        // Inside an archive a member never becomes a real path; a recognized
        // archive file opens as an archive. Both rules live in one leaf module.
        if let Some(kind) = kind
            && let Some(effect) = archive::open(&self.location, &path, kind)
        {
            return effect;
        }
        match kind {
            Some(EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory)) => {
                Effect::Navigate { location: Location::Directory(path), selected: None }
            }
            Some(EntryKind::File | EntryKind::Symlink(SymlinkKind::File)) => Effect::OpenFile { path },
            Some(EntryKind::Symlink(SymlinkKind::Missing | SymlinkKind::Other) | EntryKind::Other) => {
                Effect::CannotOpen { path }
            }
            None => Effect::None,
        }
    }

    fn go_to_parent(&mut self) -> Effect {
        if let Some(effect) = archive::parent(&self.location) {
            self.close_search_scope();
            return effect;
        }
        // A virtual place has no filesystem parent; the old tfm went home.
        let Location::Directory(path) = &self.location else {
            return Effect::GoHome;
        };
        let Some(parent) = path.parent() else {
            return Effect::None;
        };
        let selected = Some(path.clone());
        let parent = parent.to_owned();
        self.close_search_scope();
        Effect::Navigate { location: Location::Directory(parent), selected }
    }

    fn toggle_hidden_files(&mut self) -> Effect {
        self.preferences.show_hidden = !self.preferences.show_hidden;
        self.rebuild_visible();
        self.restore_focus(FocusRequest::Preserve);
        self.prune_selection();
        self.schedule_search_if_recursive();
        let rearm = self.rearm_filter();
        if rearm == Effect::None { self.effect_after_search() } else { rearm }
    }

    fn toggle_view(&mut self) -> Effect {
        self.preferences.view = self.preferences.view.toggled();
        Effect::None
    }

    fn reset_preferences(&mut self, preferences: Preferences, select_first: bool) -> Effect {
        self.preferences = preferences;
        self.resort();
        self.rebuild_visible();
        self.repair_search_focus(select_first);
        self.schedule_search_if_recursive();
        let rearm = self.rearm_filter();
        if rearm == Effect::None { self.effect_after_search() } else { rearm }
    }

    fn set_sort(&mut self, mode: SortMode) -> Effect {
        self.preferences.sort = mode;
        self.resort();
        self.sort_search_hits();
        self.rebuild_visible();
        self.rearm_filter()
    }

    fn reverse_sort(&mut self) -> Effect {
        self.preferences.direction = match self.preferences.direction {
            SortDirection::Ascending => SortDirection::Descending,
            SortDirection::Descending => SortDirection::Ascending,
        };
        self.resort();
        self.sort_search_hits();
        self.rebuild_visible();
        self.rearm_filter()
    }

    fn zoom(&mut self, delta: i8) -> Effect {
        self.preferences.zoom = (self.preferences.zoom + delta).clamp(geometry::ZOOM_MIN, geometry::ZOOM_MAX);
        Effect::None
    }
}

/// Rank one ready listing for a filter query without mutating the browser.
///
/// The indices point into `entries` and are ordered by directories, match
/// rank, and the active sort. Hidden entries follow the current preference.
#[must_use]
fn is_hidden(entry: &Entry) -> bool {
    entry.is_hidden()
}

#[cfg(test)]
mod tests {
    use super::{
        Browser, Effect, EntryKind, Event, FilterPhase, Focus, FocusMove, Location, Phase, Preferences, Search,
        SearchPhase, SearchScope, SortDirection, SortMode, SymlinkKind, ViewMode,
    };
    use crate::fs::listing::{Entry, EntryAccess};
    use crate::fs::search::{Rank, RankClass, SearchError, SearchHit, SearchOutcome};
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
        assert!(matches!(effect, Effect::Load { .. }));
        let generation = match effect {
            Effect::Load { generation, .. } => generation,
            other => panic!("unexpected effect {other:?}"),
        };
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

    #[test]
    fn starts_loading_and_requests_the_first_directory() {
        let (browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());

        assert!(matches!(browser.phase(), Phase::Loading { .. }));
        assert_eq!(browser.location(), &Location::Directory(PathBuf::from("/dir")));
        assert_eq!(generation_of(&effect), 1);
    }

    #[test]
    fn focus_first_seeds_a_focus_without_selecting() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        let effect =
            browser.transition(Event::NavigateUnfocused { location: Location::Directory(PathBuf::from("/other")) });
        let generation = generation_of(&effect);
        browser.transition(Event::ListingBatch {
            generation,
            entries: vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)],
            done: true,
        });
        assert_eq!(browser.focus(), &Focus::None);

        browser.transition(Event::FocusFirst);

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert!(browser.selection().is_empty(), "seeding focuses, it does not select");
    }

    #[test]
    fn arrow_moves_select_the_focused_entry_and_clamp() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("b")));
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(focused(&browser), PathBuf::from("b"));
        browser.transition(Event::MoveFocus(FocusMove::Previous));
        assert_eq!(focused(&browser), PathBuf::from("a"));
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("a")));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: Some(PathBuf::from("a")) });
    }

    #[test]
    fn page_moves_clamp_to_the_list() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        browser.transition(Event::MoveFocus(FocusMove::ByCount { count: 50, backwards: false }));
        assert_eq!(focused(&browser), PathBuf::from("b"));
        browser.transition(Event::MoveFocus(FocusMove::ByCount { count: 50, backwards: true }));
        assert_eq!(focused(&browser), PathBuf::from("a"));
    }

    #[test]
    fn range_moves_keep_the_anchor_and_select_the_range() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry("b", EntryKind::File, None),
            entry("c", EntryKind::File, None),
        ]);
        browser.transition(Event::MoveFocus(FocusMove::Last));

        browser.transition(Event::ExtendFocus(FocusMove::Previous));
        browser.transition(Event::ExtendFocus(FocusMove::Previous));

        assert_eq!(focused(&browser), PathBuf::from("a"));
        assert_eq!(browser.selection().len(), 3);
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: Some(PathBuf::from("c")) });

        browser.transition(Event::ExtendFocus(FocusMove::Next));
        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert_eq!(browser.selection().len(), 2, "the range shrinks back toward the anchor");
        assert!(browser.selection().contains(&PathBuf::from("b")));
        assert!(browser.selection().contains(&PathBuf::from("c")));
    }

    #[test]
    fn range_to_uses_the_persistent_anchor() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry("b", EntryKind::File, None),
            entry("c", EntryKind::File, None),
        ]);
        browser.transition(Event::Click { path: PathBuf::from("a") });

        browser.transition(Event::RangeTo { path: PathBuf::from("c") });

        assert_eq!(browser.selection().len(), 3);
        assert_eq!(focused(&browser), PathBuf::from("c"));

        browser.transition(Event::ToggleAt { path: PathBuf::from("b") });
        assert_eq!(browser.selection().len(), 2, "ctrl-style toggle re-anchors and flips membership");
        assert!(!browser.selection().contains(&PathBuf::from("b")));
        assert_eq!(focused(&browser), PathBuf::from("b"));
    }

    #[test]
    fn a_context_click_keeps_a_selection_that_already_contains_the_item() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry("b", EntryKind::File, None),
            entry("c", EntryKind::File, None),
        ]);
        browser.transition(Event::Click { path: PathBuf::from("a") });
        browser.transition(Event::ToggleAt { path: PathBuf::from("b") });

        browser.transition(Event::ContextClick { path: PathBuf::from("a") });

        assert_eq!(browser.selection().len(), 2, "a member keeps the whole selection");
        assert_eq!(focused(&browser), PathBuf::from("a"));
        assert_eq!(browser.selection_anchor(), Some(PathBuf::from("a")));
    }

    #[test]
    fn a_context_click_replaces_the_selection_for_an_unselected_item() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry("b", EntryKind::File, None),
            entry("c", EntryKind::File, None),
        ]);
        browser.transition(Event::Click { path: PathBuf::from("a") });
        browser.transition(Event::ToggleAt { path: PathBuf::from("b") });

        browser.transition(Event::ContextClick { path: PathBuf::from("c") });

        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("c")));
        assert_eq!(focused(&browser), PathBuf::from("c"));
    }

    #[test]
    fn a_context_click_never_navigates() {
        let mut browser = started(vec![entry("folder", EntryKind::Directory, None)]);
        let effect = browser.transition(Event::ContextClick { path: PathBuf::from("folder") });
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn toggle_at_keeps_the_rest_of_the_selection() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("a") });

        browser.transition(Event::ToggleAt { path: PathBuf::from("b") });
        assert_eq!(browser.selection().len(), 2);
        browser.transition(Event::ToggleAt { path: PathBuf::from("b") });
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("a")));
    }

    #[test]
    fn space_toggles_without_moving() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::MoveFocus(FocusMove::Next));

        browser.transition(Event::ToggleSelection);
        assert_eq!(focused(&browser), PathBuf::from("b"));
        assert!(browser.selection().is_empty());
        browser.transition(Event::ToggleSelection);
        assert_eq!(browser.selection().len(), 1);
    }

    #[test]
    fn a_clamped_move_changes_nothing() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let before = browser.clone();

        browser.transition(Event::MoveFocus(FocusMove::Previous));

        assert_eq!(browser, before, "the edge clamp leaves focus and selection untouched");
    }

    #[test]
    fn an_empty_area_click_clears_selection_and_focus() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::SelectAll);
        browser.transition(Event::MoveFocus(FocusMove::Next));

        browser.transition(Event::EmptyAreaClick);

        assert!(browser.selection().is_empty());
        assert_eq!(browser.focus(), &Focus::None);
    }

    #[test]
    fn selecting_all_and_clearing_work_on_visible_entries() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        browser.transition(Event::SelectAll);
        assert_eq!(browser.selection().len(), 2);
        browser.transition(Event::EmptyAreaClick);
        assert!(browser.selection().is_empty());
    }

    #[test]
    fn inverting_flips_every_visible_membership_and_keeps_focus() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry("b", EntryKind::File, None),
            entry("c", EntryKind::File, None),
        ]);
        browser.transition(Event::Click { path: PathBuf::from("a") });
        let focus = browser.focus().clone();

        browser.transition(Event::InvertSelection);
        assert_eq!(browser.selection().len(), 2);
        assert!(!browser.selection().contains(&PathBuf::from("a")));
        assert!(browser.selection().contains(&PathBuf::from("b")));
        assert!(browser.selection().contains(&PathBuf::from("c")));
        assert_eq!(browser.focus(), &focus, "inverting never moves focus");

        browser.transition(Event::InvertSelection);
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("a")));
    }

    #[test]
    fn clearing_the_selection_keeps_the_focus_highlight() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("b") });
        let focus = browser.focus().clone();

        browser.transition(Event::ClearSelection);

        assert!(browser.selection().is_empty());
        assert_eq!(browser.focus(), &focus);
    }

    #[test]
    fn hidden_entry_count_ignores_the_visibility_filter() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry(".hidden", EntryKind::File, None),
            entry(".also", EntryKind::File, None),
        ]);

        assert_eq!(browser.hidden_entry_count(), 2);
        assert_eq!(browser.visible_entries().len(), 1);
        browser.transition(Event::ToggleHiddenFiles);
        assert_eq!(browser.hidden_entry_count(), 2);
        assert_eq!(browser.visible_entries().len(), 3);
    }

    #[test]
    fn opening_directories_files_and_symlinks_uses_the_target_kind() {
        let mut browser = started(vec![
            entry("dir", EntryKind::Directory, None),
            entry("file", EntryKind::File, None),
            entry("to-dir", EntryKind::Symlink(SymlinkKind::Directory), None),
            entry("to-file", EntryKind::Symlink(SymlinkKind::File), None),
            entry("broken", EntryKind::Symlink(SymlinkKind::Missing), None),
        ]);
        // Display order: folders and directory symlinks first, then files by name.
        assert_eq!(
            paths(&browser),
            vec![
                PathBuf::from("dir"),
                PathBuf::from("to-dir"),
                PathBuf::from("broken"),
                PathBuf::from("file"),
                PathBuf::from("to-file"),
            ]
        );

        assert_eq!(
            browser.transition(Event::OpenFocused),
            Effect::Navigate { location: Location::Directory(PathBuf::from("dir")), selected: None }
        );
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(
            browser.transition(Event::OpenFocused),
            Effect::Navigate { location: Location::Directory(PathBuf::from("to-dir")), selected: None }
        );
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.transition(Event::OpenFocused), Effect::CannotOpen { path: PathBuf::from("broken") });
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.transition(Event::OpenFocused), Effect::OpenFile { path: PathBuf::from("file") });
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.transition(Event::OpenFocused), Effect::OpenFile { path: PathBuf::from("to-file") });
    }

    #[test]
    fn going_to_parent_selects_the_current_directory() {
        let mut browser = started(Vec::new());

        assert_eq!(
            browser.transition(Event::GoToParent),
            Effect::Navigate {
                location: Location::Directory(PathBuf::from("/")),
                selected: Some(PathBuf::from("/dir"))
            }
        );
    }

    fn archive_browser(inner: &str, entries: Vec<Entry>) -> Browser {
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from(inner));
        let (mut browser, effect) = Browser::start(location, prefs());
        let Effect::Load { generation, .. } = effect else { panic!("unexpected effect {effect:?}") };
        browser.transition(Event::ListingBatch { generation, entries, done: true });
        browser.transition(Event::FocusFirst);
        browser
    }

    fn member(name: &str, inner: &str, kind: EntryKind) -> Entry {
        Entry {
            path: PathBuf::from(crate::fs::archive::scheme::format(
                std::path::Path::new("/tmp/a.zip"),
                std::path::Path::new(inner),
            )),
            name: OsString::from(name),
            kind,
            access: EntryAccess::ReadOnly,
            size: None,
            modified: None,
            executable: false,
        }
    }

    #[test]
    fn parent_steps_up_inner_directories_then_leaves_the_archive() {
        let mut browser = archive_browser("dir/sub", Vec::new());
        assert_eq!(
            browser.transition(Event::GoToParent),
            Effect::Navigate {
                location: Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("dir")),
                selected: Some(PathBuf::from("archive:///tmp/a.zip!/dir/sub")),
            }
        );

        let mut browser = archive_browser("", Vec::new());
        assert_eq!(
            browser.transition(Event::GoToParent),
            Effect::Navigate {
                location: Location::Directory(PathBuf::from("/tmp")),
                selected: Some(PathBuf::from("/tmp/a.zip"))
            }
        );
    }

    #[test]
    fn a_directory_member_navigates_deeper() {
        let mut browser = archive_browser("", vec![member("dir", "dir", EntryKind::Directory)]);
        assert_eq!(
            browser.transition(Event::OpenFocused),
            Effect::Navigate {
                location: Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("dir")),
                selected: None
            }
        );
    }

    #[test]
    fn a_file_member_is_reported_as_a_member() {
        let mut browser = archive_browser("", vec![member("a.txt", "a.txt", EntryKind::File)]);
        assert_eq!(
            browser.transition(Event::OpenFocused),
            Effect::OpenArchiveMember { archive: PathBuf::from("/tmp/a.zip"), member: PathBuf::from("a.txt") }
        );
    }

    #[test]
    fn a_recognized_archive_file_opens_as_an_archive() {
        let mut browser = started(vec![entry("a.zip", EntryKind::File, None)]);
        assert_eq!(
            browser.transition(Event::OpenFocused),
            Effect::Navigate { location: Location::archive(PathBuf::from("a.zip"), PathBuf::new()), selected: None }
        );
    }

    #[test]
    fn hidden_files_toggle_without_another_read() {
        let mut browser = started(vec![entry(".hidden", EntryKind::File, None), entry("show", EntryKind::File, None)]);
        assert_eq!(paths(&browser), vec![PathBuf::from("show")]);

        browser.transition(Event::ToggleHiddenFiles);
        assert_eq!(paths(&browser).len(), 2);
        browser.transition(Event::ToggleHiddenFiles);
        assert_eq!(paths(&browser), vec![PathBuf::from("show")]);
    }

    #[test]
    fn hiding_the_focused_entry_moves_focus() {
        let mut browser = started(vec![entry(".hidden", EntryKind::File, None), entry("show", EntryKind::File, None)]);
        browser.transition(Event::ToggleHiddenFiles);
        browser.transition(Event::MoveFocus(FocusMove::Previous));
        assert_eq!(focused(&browser), PathBuf::from(".hidden"));

        browser.transition(Event::ToggleHiddenFiles);

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("show"), anchor: None });
        assert!(browser.selection().is_empty(), "the hidden entry leaves the selection");
    }

    #[test]
    fn sorting_keeps_focus_and_folders_first() {
        let mut browser = started(vec![
            entry("z", EntryKind::File, Some(1)),
            entry("b", EntryKind::Directory, None),
            entry("a", EntryKind::File, Some(9)),
        ]);
        browser.transition(Event::MoveFocus(FocusMove::Last));
        let focused_path = focused(&browser);

        browser.transition(Event::SetSort(SortMode::Name));

        assert_eq!(focused(&browser), focused_path);
        assert_eq!(paths(&browser)[0], PathBuf::from("b"));
        assert_eq!(paths(&browser)[1], PathBuf::from("a"));
    }

    #[test]
    fn size_sorting_uses_descending_as_its_natural_direction() {
        let mut browser =
            started(vec![entry("small", EntryKind::File, Some(1)), entry("big", EntryKind::File, Some(9))]);

        browser.transition(Event::SetSort(SortMode::Size));

        assert_eq!(paths(&browser)[0], PathBuf::from("big"));
        browser.transition(Event::ReverseSort);
        assert_eq!(paths(&browser)[0], PathBuf::from("small"));
    }

    #[test]
    fn missing_metadata_sorts_after_known_values() {
        let mut browser = started(vec![entry("none", EntryKind::File, None), entry("known", EntryKind::File, Some(1))]);

        browser.transition(Event::SetSort(SortMode::Size));

        assert_eq!(paths(&browser)[0], PathBuf::from("known"));
        browser.transition(Event::ReverseSort);
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("known"), PathBuf::from("none")],
            "missing size stays last in ascending order too"
        );
    }

    #[test]
    fn missing_modified_time_stays_last_in_both_directions() {
        let mut older = entry("older", EntryKind::File, None);
        older.modified = Some(std::time::SystemTime::UNIX_EPOCH);
        let mut newer = entry("newer", EntryKind::File, None);
        newer.modified = Some(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(60));
        let mut browser = started(vec![entry("none", EntryKind::File, None), older, newer]);

        browser.transition(Event::SetSort(SortMode::Modified));
        assert_eq!(paths(&browser), vec![PathBuf::from("newer"), PathBuf::from("older"), PathBuf::from("none")]);
        browser.transition(Event::ReverseSort);
        assert_eq!(paths(&browser), vec![PathBuf::from("older"), PathBuf::from("newer"), PathBuf::from("none")]);
    }

    #[test]
    fn set_selection_ignores_hidden_and_filtered_out_entries() {
        let mut browser = started(vec![
            entry("cat.txt", EntryKind::File, None),
            entry("dog.txt", EntryKind::File, None),
            entry(".hidden", EntryKind::File, None),
        ]);
        browser.transition(Event::SetSelection(vec![PathBuf::from(".hidden"), PathBuf::from("cat.txt")]));
        assert_eq!(browser.selection().iter().cloned().collect::<Vec<_>>(), vec![PathBuf::from("cat.txt")]);
        assert_eq!(focused(&browser), PathBuf::from("cat.txt"));

        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        let listing = browser.listing_generation();
        browser.transition(Event::FilterRanked {
            generation,
            listing_generation: listing,
            paths: vec![PathBuf::from("cat.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")]);

        browser.transition(Event::SetSelection(vec![PathBuf::from("dog.txt")]));
        assert!(browser.selection().is_empty(), "a filtered-out path is not selected");
        assert_eq!(browser.focus(), &Focus::None);
        browser.transition(Event::SetSelection(vec![PathBuf::from("cat.txt")]));
        assert_eq!(browser.selection().iter().cloned().collect::<Vec<_>>(), vec![PathBuf::from("cat.txt")]);
    }

    #[test]
    fn zoom_changes_one_level_and_clamps() {
        let mut browser = started(Vec::new());

        assert_eq!(browser.transition(Event::ZoomIn), Effect::None);
        assert_eq!(browser.preferences().zoom, 1);
        for _ in 0..10 {
            browser.transition(Event::ZoomIn);
        }
        assert_eq!(browser.preferences().zoom, 4);
        for _ in 0..10 {
            browser.transition(Event::ZoomOut);
        }
        assert_eq!(browser.preferences().zoom, -2);
    }

    #[test]
    fn the_view_toggles_between_grid_and_list() {
        let mut browser = started(Vec::new());
        assert_eq!(browser.preferences().view, ViewMode::Grid);

        browser.transition(Event::ToggleView);
        assert_eq!(browser.preferences().view, ViewMode::List);
        browser.transition(Event::ToggleView);
        assert_eq!(browser.preferences().view, ViewMode::Grid);
    }

    fn rank(class: RankClass) -> Rank {
        Rank { class, start: 0, gaps: 0, ranges: std::iter::once(0..1).collect() }
    }

    fn hit(name: &str, kind: EntryKind, class: RankClass) -> SearchHit {
        SearchHit { entry: entry(name, kind, None), rank: rank(class) }
    }

    fn search_open(browser: &Browser) -> (&str, &SearchScope) {
        match browser.search() {
            Search::Open { query, scope } => (query, scope),
            Search::Closed => panic!("expected an open search"),
        }
    }

    #[test]
    fn opening_a_filter_ranks_matches_and_selects_the_first() {
        let mut browser = started(vec![
            entry("tail-cat", EntryKind::File, None),
            entry("cat.txt", EntryKind::File, None),
            entry("dog.txt", EntryKind::File, None),
        ]);

        let effect = browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });

        assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the first rank is scheduled");
        assert_eq!(search_open(&browser).0, "cat");
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Pending)));

        let generation = browser.search_generation();
        let effect = browser.transition(Event::SearchDue { generation });
        assert!(matches!(effect, Effect::RankFilter { .. }), "the rank goes to a worker");
        let listing = browser.generation;
        browser.transition(Event::FilterRanked {
            generation,
            listing_generation: listing,
            paths: vec![PathBuf::from("cat.txt"), PathBuf::from("tail-cat")],
        });

        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt"), PathBuf::from("tail-cat")]);
        assert_eq!(focused(&browser), PathBuf::from("cat.txt"));
    }

    #[test]
    fn a_held_rank_leaves_the_previous_results_visible() {
        let mut browser =
            started(vec![entry("cat.txt", EntryKind::File, None), entry("dog.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let opening = browser.search_generation();
        browser.transition(Event::SearchDue { generation: opening });
        let listing = browser.generation;
        browser.transition(Event::FilterRanked {
            generation: opening,
            listing_generation: listing,
            paths: vec![PathBuf::from("cat.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")]);

        browser.transition(Event::ReplaceSearch { query: "dog".to_owned(), recursive: false });
        let generation = browser.search_generation();
        let effect = browser.transition(Event::SearchDue { generation });
        assert!(matches!(effect, Effect::RankFilter { .. }), "the filter rank goes to a worker");
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")], "the old results stay while ranking");
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Ranking { .. })));
    }

    #[test]
    fn a_stale_rank_is_dropped() {
        let mut browser = started(vec![
            entry("cat.txt", EntryKind::File, None),
            entry("dog.txt", EntryKind::File, None),
            entry("bird.txt", EntryKind::File, None),
        ]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let old_generation = browser.search_generation();
        let old_listing = browser.generation;
        browser.transition(Event::SearchDue { generation: old_generation });
        browser.transition(Event::FilterRanked {
            generation: old_generation,
            listing_generation: old_listing,
            paths: vec![PathBuf::from("cat.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")]);

        browser.transition(Event::ReplaceSearch { query: "bird".to_owned(), recursive: false });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        browser.transition(Event::ReplaceSearch { query: "dog".to_owned(), recursive: false });
        let newest = browser.search_generation();
        browser.transition(Event::SearchDue { generation: newest });

        browser.transition(Event::FilterRanked {
            generation: old_generation,
            listing_generation: old_listing,
            paths: vec![PathBuf::from("tail-cat")],
        });

        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")], "the stale rank changes nothing");
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Ranking { .. })));
    }

    #[test]
    fn the_settle_replaces_visible_only_on_a_current_generation() {
        let mut browser =
            started(vec![entry("cat.txt", EntryKind::File, None), entry("dog.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let opening = browser.search_generation();
        browser.transition(Event::SearchDue { generation: opening });
        let listing = browser.generation;
        browser.transition(Event::FilterRanked {
            generation: opening,
            listing_generation: listing,
            paths: vec![PathBuf::from("cat.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")]);

        browser.transition(Event::ReplaceSearch { query: "dog".to_owned(), recursive: false });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });

        browser.transition(Event::FilterRanked {
            generation,
            listing_generation: listing + 1,
            paths: vec![PathBuf::from("dog.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")], "a wrong listing generation is dropped");

        browser.transition(Event::FilterRanked {
            generation,
            listing_generation: listing,
            paths: vec![PathBuf::from("dog.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("dog.txt")], "the current rank replaces the results");
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Ready)));
    }

    #[test]
    fn an_empty_query_shows_the_full_listing_and_stays_open() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        let effect = browser.transition(Event::OpenSearch { query: String::new(), recursive: false });

        assert_eq!(effect, Effect::None);
        assert_eq!(search_open(&browser).0, "");
        assert_eq!(paths(&browser).len(), 2);
    }

    #[test]
    fn closing_restores_focus_by_path_and_clears_the_query() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::Click { path: PathBuf::from("b") });
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let opening = browser.search_generation();
        browser.transition(Event::SearchDue { generation: opening });
        let listing = browser.generation;
        browser.transition(Event::FilterRanked {
            generation: opening,
            listing_generation: listing,
            paths: vec![PathBuf::from("a")],
        });
        assert_eq!(focused(&browser), PathBuf::from("a"));

        browser.transition(Event::CloseSearch);

        assert!(matches!(browser.search(), Search::Closed));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert_eq!(paths(&browser).len(), 2);
    }

    #[test]
    fn a_new_query_and_a_close_bump_the_search_generation() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let before = browser.search_generation();

        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let opened = browser.search_generation();
        browser.transition(Event::ReplaceSearch { query: "b".to_owned(), recursive: false });
        let replaced = browser.search_generation();
        browser.transition(Event::CloseSearch);
        let closed = browser.search_generation();

        assert!(opened > before && replaced > opened && closed > replaced);
    }

    #[test]
    fn a_stale_search_result_changes_nothing() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });
        let before = browser.clone();

        browser.transition(Event::SearchLoaded {
            generation: browser.search_generation().saturating_sub(1),
            outcome: SearchOutcome::Found(vec![hit("stale", EntryKind::File, RankClass::Prefix)]),
        });

        assert_eq!(browser, before);
    }

    #[test]
    fn the_debounce_starts_only_the_current_generation() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });
        let generation = browser.search_generation();
        assert!(matches!(search_open(&browser).1, SearchScope::Recursive(SearchPhase::Pending)));

        assert_eq!(browser.transition(Event::SearchDue { generation: generation.saturating_sub(1) }), Effect::None);
        let effect = browser.transition(Event::SearchDue { generation });

        match effect {
            Effect::Walk { root, query, generation: stamped, show_hidden } => {
                assert_eq!(root, PathBuf::from("/dir"));
                assert_eq!(query, "a");
                assert_eq!(stamped, generation);
                assert!(!show_hidden);
            }
            other => panic!("expected a walk, got {other:?}"),
        }
    }

    #[test]
    fn a_current_result_selects_the_best_hit() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });

        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![
                hit("tail-cat", EntryKind::File, RankClass::Substring),
                hit("cat-dir", EntryKind::Directory, RankClass::Prefix),
                hit("cat-file", EntryKind::File, RankClass::Prefix),
            ]),
        });

        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("cat-dir"), PathBuf::from("cat-file"), PathBuf::from("tail-cat")]
        );
        assert_eq!(focused(&browser), PathBuf::from("cat-dir"));
        assert!(browser.selection().contains(&PathBuf::from("cat-dir")));
    }

    #[test]
    fn activation_opens_the_focused_hit_not_the_ranked_first() {
        let mut browser =
            started(vec![entry("a", EntryKind::File, None), entry("cat-dir", EntryKind::Directory, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![
                hit("cat-file", EntryKind::File, RankClass::Prefix),
                hit("cat-dir", EntryKind::Directory, RankClass::Prefix),
            ]),
        });
        browser.transition(Event::MoveFocus(FocusMove::Next));

        let effect = browser.transition(Event::ActivateSearch);

        assert_eq!(effect, Effect::OpenFile { path: PathBuf::from("cat-file") });
        assert!(matches!(browser.search(), Search::Closed));
    }

    #[test]
    fn activation_falls_back_to_a_directory_before_a_file_without_focus() {
        let mut browser =
            started(vec![entry("a", EntryKind::File, None), entry("cat-dir", EntryKind::Directory, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![
                hit("cat-file", EntryKind::File, RankClass::Prefix),
                hit("cat-dir", EntryKind::Directory, RankClass::Prefix),
            ]),
        });
        browser.focus = Focus::None;

        let effect = browser.transition(Event::ActivateSearch);

        assert_eq!(
            effect,
            Effect::Navigate { location: Location::Directory(PathBuf::from("cat-dir")), selected: None }
        );
    }

    #[test]
    fn activation_falls_back_to_a_file_and_closes_when_nothing_matches() {
        let mut browser = started(vec![entry("cat.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let opening = browser.search_generation();
        browser.transition(Event::SearchDue { generation: opening });
        let listing = browser.generation;
        browser.transition(Event::FilterRanked {
            generation: opening,
            listing_generation: listing,
            paths: vec![PathBuf::from("cat.txt")],
        });
        assert_eq!(browser.transition(Event::ActivateSearch), Effect::OpenFile { path: PathBuf::from("cat.txt") });
        assert!(matches!(browser.search(), Search::Closed));

        browser.transition(Event::OpenSearch { query: "zzz".to_owned(), recursive: false });
        let empty = browser.search_generation();
        browser.transition(Event::SearchDue { generation: empty });
        browser.transition(Event::FilterRanked { generation: empty, listing_generation: listing, paths: Vec::new() });
        assert_eq!(browser.transition(Event::ActivateSearch), Effect::None);
        assert!(matches!(browser.search(), Search::Closed));
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")]);
    }

    #[test]
    fn activating_before_a_rank_settles_still_closes_an_empty_search() {
        let mut browser = started(vec![entry("cat.txt", EntryKind::File, None)]);
        // No `SearchDue` or `FilterRanked`: the activation races the worker and
        // the inline rank finds nothing.
        browser.transition(Event::OpenSearch { query: "zzz".to_owned(), recursive: false });
        assert!(matches!(browser.search(), Search::Open { .. }));
        assert_eq!(browser.transition(Event::ActivateSearch), Effect::None);
        assert!(matches!(browser.search(), Search::Closed), "the empty pane closes");
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")], "the listing stays");
    }

    #[test]
    fn a_failed_walk_stays_open_and_reports_the_error() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });
        let generation = browser.search_generation();
        let error = SearchError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS };

        browser.transition(Event::SearchLoaded { generation, outcome: SearchOutcome::Failed(error.clone()) });

        assert!(
            matches!(search_open(&browser).1, SearchScope::Recursive(SearchPhase::Failed { error: found }) if *found == error)
        );
    }

    #[test]
    fn navigating_closes_the_search_and_hidden_toggles_rebuild_it() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });
        let before = browser.search_generation();
        browser.transition(Event::Navigate { location: Location::Directory(PathBuf::from("/other")), selected: None });
        assert!(matches!(browser.search(), Search::Closed));
        assert!(browser.search_generation() > before);

        let mut browser = started(vec![entry(".hidden-a", EntryKind::File, None), entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        assert_eq!(paths(&browser).len(), 1, "the hidden entry starts out");
        browser.transition(Event::ToggleHiddenFiles);
        assert_eq!(paths(&browser).len(), 2, "a filtered toggle rebuilds the cache");

        browser.transition(Event::ReplaceSearch { query: "a".to_owned(), recursive: true });
        browser.transition(Event::ToggleHiddenFiles);
        assert!(matches!(search_open(&browser).1, SearchScope::Recursive(SearchPhase::Pending)));
        assert_eq!(paths(&browser).len(), 1, "the recursive toggle hides it again");
    }

    #[test]
    fn sorting_orders_recursive_hits_inside_one_rank() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "x".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![
                hit("x-b", EntryKind::File, RankClass::Prefix),
                hit("x-a", EntryKind::File, RankClass::Prefix),
            ]),
        });

        browser.transition(Event::SetSort(SortMode::Name));
        let names: Vec<_> = browser.visible_entries().iter().map(|entry| entry.name.clone()).collect();
        assert_eq!(names, vec![OsString::from("x-a"), OsString::from("x-b")]);
    }

    #[test]
    fn a_sort_change_during_a_pending_filter_keeps_the_matching_set() {
        let mut browser = started(vec![
            entry("a.txt", EntryKind::File, Some(10)),
            entry("b.txt", EntryKind::File, Some(100)),
            entry("c a.txt", EntryKind::File, Some(50)),
        ]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let search_generation = browser.search_generation();
        let Effect::RankFilter { generation: _, listing_generation: _, entries } =
            browser.transition(Event::SearchDue { generation: search_generation })
        else {
            panic!("expected a rank job");
        };
        let indices = super::rank_filtered(&entries, "a", prefs());
        let paths: Vec<PathBuf> =
            indices.iter().filter_map(|index| entries.get(*index).map(|entry| entry.path.clone())).collect();
        let Effect::RankFilter { generation: rearmed, listing_generation: rearmed_listing, .. } =
            browser.transition(Event::SetSort(SortMode::Size))
        else {
            panic!("a pending rank is re-armed");
        };
        assert_ne!(rearmed, search_generation);
        browser.transition(Event::FilterRanked { generation: rearmed, listing_generation: rearmed_listing, paths });
        let names: Vec<_> = browser.visible_entries().iter().map(|entry| entry.name.clone()).collect();
        assert_eq!(names, vec![OsString::from("a.txt"), OsString::from("c a.txt")], "only matches, in rank order");
    }

    #[test]
    fn a_rearmed_pending_filter_schedules_a_new_generation() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let old = browser.search_generation();
        let Effect::ScheduleSearch { generation: fresh } = browser.transition(Event::ToggleHiddenFiles) else {
            panic!("the pending filter is re-armed");
        };
        assert_ne!(fresh, old, "the re-armed debounce is distinguishable");

        assert_eq!(browser.transition(Event::SearchDue { generation: old }), Effect::None);
        assert!(matches!(browser.search(), Search::Open { scope: SearchScope::Filter(FilterPhase::Pending), .. }));
        assert!(matches!(browser.transition(Event::SearchDue { generation: fresh }), Effect::RankFilter { .. }));
    }

    #[test]
    fn a_rearmed_filter_result_ignores_the_old_job_token() {
        let mut browser =
            started(vec![entry("a.txt", EntryKind::File, Some(10)), entry("b.txt", EntryKind::File, Some(100))]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let old = browser.search_generation();
        let Effect::RankFilter { listing_generation, entries, .. } =
            browser.transition(Event::SearchDue { generation: old })
        else {
            panic!("expected a rank job");
        };
        let Effect::RankFilter { generation: fresh, listing_generation: fresh_listing, .. } =
            browser.transition(Event::SetSort(SortMode::Size))
        else {
            panic!("the rank is re-armed");
        };
        assert_ne!(fresh, old, "the re-armed job is distinguishable");
        assert_eq!(fresh_listing, listing_generation);
        assert_eq!(entries.len(), 2, "the snapshot still carries the listing entries");

        browser.transition(Event::FilterRanked {
            generation: old,
            listing_generation,
            paths: vec![PathBuf::from("a.txt")],
        });
        assert!(
            matches!(browser.search(), Search::Open { scope: SearchScope::Filter(FilterPhase::Ranking { .. }), .. }),
            "the stale job leaves the re-armed phase waiting"
        );
        browser.transition(Event::FilterRanked {
            generation: fresh,
            listing_generation: fresh_listing,
            paths: vec![PathBuf::from("b.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("b.txt")]);
    }

    #[test]
    fn filtered_visible_indices_follow_a_sort_or_stats_reorder() {
        let mut browser = started(vec![
            entry("a.txt", EntryKind::File, Some(10)),
            entry("b.txt", EntryKind::File, Some(100)),
            entry("c.txt", EntryKind::File, Some(1)),
        ]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: false });
        let first = browser.search_generation();
        browser.transition(Event::SearchDue { generation: first });
        let listing = browser.listing_generation();
        browser.transition(Event::FilterRanked {
            generation: first,
            listing_generation: listing,
            paths: vec![PathBuf::from("a.txt")],
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("a.txt")]);

        browser.transition(Event::ReplaceSearch { query: "b".to_owned(), recursive: false });
        let second = browser.search_generation();
        browser.transition(Event::SearchDue { generation: second });
        assert_eq!(paths(&browser), vec![PathBuf::from("a.txt")], "old filtered set stays while ranking");

        let Effect::RankFilter { .. } = browser.transition(Event::SetSort(SortMode::Size)) else {
            panic!("sort re-arms the rank");
        };
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("a.txt")],
            "the filtered index follows its path across the sort"
        );

        let update = |name: &str, size: u64| crate::fs::listing::StatUpdate {
            path: PathBuf::from(name),
            access: EntryAccess::Unknown,
            size: Some(size),
            modified: None,
            kind: None,
            executable: false,
        };
        let generation = browser.listing_generation();
        let Effect::RankFilter { .. } = browser.transition(Event::StatsLoaded {
            generation,
            updates: vec![update("a.txt", 1), update("b.txt", 100), update("c.txt", 10)],
            resort: true,
        }) else {
            panic!("stats re-arm the rank");
        };
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("a.txt")],
            "the filtered index follows its path across a stats re-sort"
        );
    }

    #[test]
    fn a_selection_on_a_settled_listing_applies_at_once() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None), entry("b.txt", EntryKind::File, None)]);
        browser.transition(Event::SetSelection(vec![PathBuf::from("b.txt"), PathBuf::from("a.txt")]));

        assert_eq!(focused(&browser), PathBuf::from("b.txt"), "the supplied order names the focus");
        assert_eq!(browser.selection().len(), 2);
    }

    #[test]
    fn filter_rank_order_is_kept_even_when_listing_order_differs() {
        let mut browser = started(vec![entry("cat", EntryKind::File, None), entry("tail", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "t".to_owned(), recursive: false });
        let search = browser.search_generation();
        let listing = browser.generation;
        assert!(matches!(browser.transition(Event::SearchDue { generation: search }), Effect::RankFilter { .. }));
        browser.transition(Event::FilterRanked {
            generation: search,
            listing_generation: listing,
            paths: vec![PathBuf::from("tail"), PathBuf::from("cat")],
        });

        assert_eq!(
            browser.visible_entries().iter().map(|entry| entry.path.clone()).collect::<Vec<_>>(),
            vec![PathBuf::from("tail"), PathBuf::from("cat")],
            "the prefix hit stays first"
        );
    }

    #[test]
    fn a_sort_change_mid_filter_keeps_the_rank_order() {
        let mut browser =
            started(vec![entry("cat.txt", EntryKind::File, Some(10)), entry("tail.txt", EntryKind::File, Some(100))]);
        browser.transition(Event::OpenSearch { query: "t".to_owned(), recursive: false });
        let search = browser.search_generation();
        let _ = browser.transition(Event::SearchDue { generation: search });
        let Effect::RankFilter { generation, listing_generation, .. } =
            browser.transition(Event::SetSort(SortMode::Size))
        else {
            panic!("the rank is re-armed");
        };
        browser.transition(Event::FilterRanked {
            generation,
            listing_generation,
            paths: vec![PathBuf::from("tail.txt"), PathBuf::from("cat.txt")],
        });

        let names: Vec<_> = browser.visible_entries().iter().map(|entry| entry.name.clone()).collect();
        assert_eq!(names, vec![OsString::from("tail.txt"), OsString::from("cat.txt")]);
    }

    #[test]
    fn a_nested_hidden_hit_is_hidden() {
        assert!(super::is_hidden(&entry("sub/.hidden", EntryKind::File, None)));
        assert!(!super::is_hidden(&entry("sub/visible", EntryKind::File, None)));
        let mut preferences = prefs();
        preferences.show_hidden = true;
        let ranked = super::rank_filtered(
            &[entry("sub/.hidden", EntryKind::File, None), entry("sub/.visible", EntryKind::File, None)],
            "hidden",
            preferences,
        );
        assert_eq!(ranked, vec![0], "the dotfile must be filtered out");
    }

    #[test]
    fn a_slash_is_a_word_separator_for_ranking() {
        let ranked = super::rank_filtered(
            &[entry("za", EntryKind::File, None), entry("z/a.txt", EntryKind::File, None)],
            "a",
            prefs(),
        );
        assert_eq!(ranked, vec![1, 0], "the path segment start outranks the substring");
    }

    #[test]
    fn activation_before_the_debounce_uses_the_live_query() {
        let mut browser =
            started(vec![entry("cat.txt", EntryKind::File, None), entry("dog.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "dog".to_owned(), recursive: false });
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Pending)));
        assert_eq!(browser.transition(Event::ActivateSearch), Effect::OpenFile { path: PathBuf::from("dog.txt") });
    }

    #[test]
    fn a_new_recursive_query_keeps_the_previous_hits_and_focus_visible() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None), entry("ab.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![
                hit("a.txt", EntryKind::File, RankClass::Prefix),
                hit("ab.txt", EntryKind::File, RankClass::Prefix),
            ]),
        });
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(focused(&browser), PathBuf::from("ab.txt"));

        // The new query is pending, so the old hits are frozen.
        browser.transition(Event::OpenSearch { query: "ab".to_owned(), recursive: true });
        browser.transition(Event::SetSort(SortMode::Name));

        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("a.txt"), PathBuf::from("ab.txt")],
            "the previous hits stay visible while the walk is pending"
        );
        assert_eq!(focused(&browser), PathBuf::from("ab.txt"), "the focused hit stays focused");
    }

    #[test]
    fn frozen_hits_stay_visible_while_a_recursive_walk_rearms_after_a_hidden_toggle() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![hit("a.txt", EntryKind::File, RankClass::Prefix)]),
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("a.txt")]);

        let effect = browser.transition(Event::ToggleHiddenFiles);

        assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the walk is restarted: {effect:?}");
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("a.txt")],
            "the hits stay frozen while the re-armed walk is pending"
        );
    }

    #[test]
    fn frozen_recursive_hits_outside_the_open_folder_stay_visible() {
        let mut browser = started(vec![entry("local.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "needle".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![hit("/sub/dir/needle.txt", EntryKind::File, RankClass::Prefix)]),
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("/sub/dir/needle.txt")]);
        assert_eq!(focused(&browser), PathBuf::from("/sub/dir/needle.txt"));

        browser.transition(Event::OpenSearch { query: "other".to_owned(), recursive: true });
        browser.transition(Event::SetSort(SortMode::Size));

        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("/sub/dir/needle.txt")],
            "frozen hits keep their own entries instead of mapping into the folder listing"
        );
        assert_eq!(focused(&browser), PathBuf::from("/sub/dir/needle.txt"));
    }

    #[test]
    fn a_hidden_toggle_during_a_rank_rearms_the_rank() {
        let mut browser = started(vec![entry("cat.txt", EntryKind::File, None)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let generation = browser.search_generation();
        let _ = browser.transition(Event::SearchDue { generation });
        assert!(matches!(browser.transition(Event::ToggleHiddenFiles), Effect::RankFilter { .. }));
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Ranking { .. })));
    }
}
