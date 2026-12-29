//! Search activation and streamed recursive hits.
//!
//! Invariants: a settled hit list opens the focused hit, so an arrow move
//! trumps the top rank. An unsettled list falls back to the live query's
//! ranking, best directory first, then best file. A hit batch appends, sorts,
//! and caps in place, and never steals a focus the user moved while it was
//! visible.

use super::{
    Browser, Effect, EntryKind, FilterPhase, Focus, FocusRequest, Location, Search, SearchHit, SearchOutcome,
    SearchPhase, SearchScope, SymlinkKind, VisibleSet, compare_search_hits, rank_filtered,
};
use crate::fs::search::SEARCH_RESULT_LIMIT;
use std::path::{Path, PathBuf};

impl Browser {
    pub(super) fn activate_search(&mut self) -> Effect {
        if !self.searching() {
            return Effect::None;
        }
        let pending_rank = matches!(
            self.search,
            Search::Open { scope: SearchScope::Filter(FilterPhase::Pending | FilterPhase::Ranking { .. }), .. }
        );
        let settled = matches!(
            &self.search,
            Search::Open {
                scope: SearchScope::Filter(FilterPhase::Ready) | SearchScope::Recursive(SearchPhase::Ready { .. }),
                ..
            }
        );
        let chosen = if settled {
            self.focused_path().and_then(|path| {
                self.visible_entries()
                    .into_iter()
                    .find(|entry| entry.path == path)
                    .map(|entry| (entry.path.clone(), entry.kind))
            })
        } else {
            None
        }
        .or_else(|| {
            if pending_rank {
                let query = self.query().unwrap_or_default().to_owned();
                let entries = self.ready_entries();
                let indices = rank_filtered(entries, &query, self.preferences);
                // An arrow move made before the rank settles still wins over
                // the top rank, as long as the highlighted entry is a match.
                let focused = self.focused_path().and_then(|path| {
                    indices.iter().find_map(|index| {
                        let entry = entries.get(*index)?;
                        (entry.path == path).then(|| (entry.path.clone(), entry.kind))
                    })
                });
                let first_file = indices.iter().find_map(|index| {
                    let entry = entries.get(*index)?;
                    (!entry.is_directory()).then(|| (entry.path.clone(), entry.kind))
                });
                let first_directory = indices.iter().find_map(|index| {
                    let entry = entries.get(*index)?;
                    entry.is_directory().then(|| (entry.path.clone(), entry.kind))
                });
                focused.or(first_directory).or(first_file)
            } else {
                let chosen = self.visible_entries().into_iter().find(|entry| {
                    matches!(entry.kind, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory))
                });
                chosen
                    .or_else(|| self.visible_entries().into_iter().next())
                    .map(|entry| (entry.path.clone(), entry.kind))
            }
        });
        let location = self.location.clone();
        self.close_search_scope();
        if let Some((path, kind)) = chosen {
            self.restore_focus(FocusRequest::Preserve);
            if let Some(effect) = super::archive::open(&location, &path, kind) {
                return effect;
            }
            match kind {
                EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => {
                    Effect::Navigate { location: Location::Directory(path), selected: None }
                }
                EntryKind::File
                | EntryKind::Symlink(SymlinkKind::File | SymlinkKind::Missing | SymlinkKind::Other)
                | EntryKind::Other => Effect::OpenFile { path },
            }
        } else {
            self.restore_focus(FocusRequest::First);
            Effect::None
        }
    }

    /// Apply one streamed hit batch while the walk runs.
    ///
    /// A stale generation, or a batch that arrives after the walk settled,
    /// changes nothing. The batch appends, re-sorts with the active
    /// preferences, keeps the cap, and repairs focus without selecting a
    /// different entry.
    pub(super) fn search_batch(&mut self, generation: u64, hits: Vec<SearchHit>, visited: usize) -> Effect {
        if generation != self.search_generation {
            return Effect::None;
        }
        let preferences = self.preferences;
        let Search::Open {
            scope: SearchScope::Recursive(SearchPhase::Walking { hits: phase_hits, visited: phase_visited }),
            ..
        } = &mut self.search
        else {
            return Effect::None;
        };
        *phase_visited = visited;
        phase_hits.extend(hits);
        phase_hits.sort_by(|left, right| compare_search_hits(left, right, preferences));
        phase_hits.truncate(SEARCH_RESULT_LIMIT);
        self.rebuild_visible();
        self.repair_search_focus(false);
        Effect::None
    }

    /// Settle one recursive walk into its final phase.
    pub(super) fn search_loaded(&mut self, generation: u64, outcome: SearchOutcome) -> Effect {
        if generation != self.search_generation {
            return Effect::None;
        }
        let Search::Open { scope: SearchScope::Recursive(_), .. } = &self.search else {
            return Effect::None;
        };
        let phase = match outcome {
            SearchOutcome::Found(mut hits) => {
                hits.sort_by(|left, right| compare_search_hits(left, right, self.preferences));
                hits.truncate(SEARCH_RESULT_LIMIT);
                SearchPhase::Ready { hits }
            }
            SearchOutcome::Canceled => SearchPhase::Ready { hits: Vec::new() },
            SearchOutcome::Failed(error) => SearchPhase::Failed { error },
        };
        let Search::Open { scope, .. } = &mut self.search else {
            return Effect::None;
        };
        *scope = SearchScope::Recursive(phase);
        self.rebuild_visible();
        self.repair_search_focus(true);
        Effect::None
    }

    /// Re-sort the hits of a walking or ready recursive search.
    pub(super) fn sort_search_hits(&mut self) {
        let preferences = self.preferences;
        if let Search::Open {
            scope: SearchScope::Recursive(SearchPhase::Walking { hits, .. } | SearchPhase::Ready { hits }),
            ..
        } = &mut self.search
        {
            hits.sort_by(|left, right| compare_search_hits(left, right, preferences));
        }
    }
}

/// The search state machine, moved here from the browser root.
impl Browser {
    pub(super) fn bump_search_generation(&mut self) -> u64 {
        self.search_generation = self.search_generation.saturating_add(1);
        self.search_generation
    }

    /// The scope one query may use: a subtree walk only in a real directory.
    pub(super) fn search_scope(&self, recursive: bool) -> SearchScope {
        if recursive && matches!(self.location, Location::Directory(_)) {
            SearchScope::Recursive(SearchPhase::Pending)
        } else {
            SearchScope::Filter(FilterPhase::Ready)
        }
    }

    pub(super) fn open_search(&mut self, query: String, recursive: bool) -> Effect {
        self.freeze_hits();
        let non_empty = !query.is_empty();
        // A seeded first keystroke ranks on the worker like any other, so the
        // old pane stays until the settle instead of ranking inline.
        let scope = match self.search_scope(recursive) {
            SearchScope::Filter(_) if non_empty => SearchScope::Filter(FilterPhase::Pending),
            other => other,
        };
        let recursive_scope = matches!(scope, SearchScope::Recursive(_));
        let filter_scope = matches!(scope, SearchScope::Filter(_));
        self.search = Search::Open { query, scope };
        let generation = self.bump_search_generation();
        self.rebuild_visible();
        self.repair_search_focus(true);
        if non_empty && (recursive_scope || filter_scope) {
            Effect::ScheduleSearch { generation }
        } else {
            Effect::None
        }
    }

    pub(super) fn replace_search(&mut self, query: String, recursive: bool) -> Effect {
        let non_empty = !query.is_empty();
        if non_empty {
            self.freeze_hits();
            // A rebuild can scan a large folder, so it waits for the debounce.
            // The previous results stay visible.
            let scope = match self.search_scope(recursive) {
                SearchScope::Filter(_) => SearchScope::Filter(FilterPhase::Pending),
                SearchScope::Recursive(_) => SearchScope::Recursive(SearchPhase::Pending),
            };
            self.search = Search::Open { query, scope };
            let generation = self.bump_search_generation();
            self.rebuild_visible();
            self.repair_search_focus(true);
            return Effect::ScheduleSearch { generation };
        }
        self.search = Search::Open { query, scope: SearchScope::Filter(FilterPhase::Ready) };
        self.bump_search_generation();
        self.rebuild_visible();
        self.repair_search_focus(true);
        Effect::None
    }

    pub(super) fn search_due(&mut self, generation: u64) -> Effect {
        if generation != self.search_generation {
            return Effect::None;
        }
        let snapshot = self.ready_snapshot();
        self.freeze_hits();
        let Search::Open { query, scope } = &mut self.search else {
            return Effect::None;
        };
        if query.is_empty() {
            return Effect::None;
        }
        if matches!(scope, SearchScope::Filter(FilterPhase::Pending)) {
            let Some(entries) = snapshot else {
                return Effect::None;
            };
            let listing_generation = self.generation;
            *scope = SearchScope::Filter(FilterPhase::Ranking { listing_generation });
            let generation = self.search_generation;
            return Effect::RankFilter { generation, listing_generation, entries };
        }
        let SearchScope::Recursive(phase @ SearchPhase::Pending) = scope else {
            return Effect::None;
        };
        let Location::Directory(root) = &self.location else {
            return Effect::None;
        };
        *phase = SearchPhase::Walking { hits: Vec::new(), visited: 0 };
        let effect = Effect::Walk {
            root: root.clone(),
            query: query.clone(),
            generation,
            show_hidden: self.preferences.show_hidden,
        };
        self.rebuild_visible();
        effect
    }

    pub(super) fn filter_ranked(&mut self, generation: u64, listing_generation: u64, paths: &[PathBuf]) -> Effect {
        if generation != self.search_generation || listing_generation != self.generation {
            return Effect::None;
        }
        if !matches!(
            &self.search,
            Search::Open {
                scope: SearchScope::Filter(FilterPhase::Ranking { listing_generation: ranked }),
                ..
            } if *ranked == listing_generation
        ) {
            return Effect::None;
        }
        if !self.has_entries() {
            return Effect::None;
        }
        let entries = self.entries();
        // The worker already ranked the paths. Map each to its current index
        // once and keep that order; sorting by index would replace rank with
        // listing order.
        let index_by_path: std::collections::HashMap<&Path, usize> =
            entries.iter().enumerate().map(|(index, entry)| (entry.path.as_path(), index)).collect();
        let indices: Vec<usize> = paths.iter().filter_map(|path| index_by_path.get(path.as_path()).copied()).collect();
        if let Search::Open { scope, .. } = &mut self.search {
            *scope = SearchScope::Filter(FilterPhase::Ready);
        }
        self.visible = VisibleSet::Filtered(indices);
        self.repair_search_focus(true);
        self.prune_selection();
        Effect::None
    }

    pub(super) fn close_search(&mut self) -> Effect {
        self.close_search_scope();
        self.restore_focus(FocusRequest::Preserve);
        self.prune_selection();
        Effect::None
    }

    pub(super) fn close_search_scope(&mut self) {
        if matches!(self.search, Search::Open { .. }) {
            self.search = Search::Closed;
        }
        self.rebuild_visible();
        self.bump_search_generation();
    }

    /// Keep the focused path visible, otherwise select the first match, or
    /// leave no focus when the listing is empty.
    pub(super) fn repair_search_focus(&mut self, select_first: bool) {
        enum Repair {
            Focus(PathBuf),
            Select(PathBuf),
            None,
        }
        let (repair, stale) = {
            let paths = self.visible_paths();
            let focused = self.focused_path().filter(|path| paths.contains(&path.as_path()));
            let repair = if let Some(path) = focused {
                Repair::Focus(path)
            } else if select_first {
                match paths.first() {
                    Some(path) => Repair::Select(path.to_path_buf()),
                    None => Repair::None,
                }
            } else {
                Repair::None
            };
            let stale: Vec<PathBuf> =
                self.selection.iter().filter(|path| !paths.contains(&path.as_path())).cloned().collect();
            (repair, stale)
        };
        match repair {
            Repair::Focus(path) => self.focus = Focus::Entry { path, anchor: None },
            Repair::Select(path) => {
                self.selection.clear();
                self.selection.insert(path.clone());
                self.focus = Focus::Entry { path: path.clone(), anchor: Some(path) };
            }
            Repair::None => self.focus = Focus::None,
        }
        for path in stale {
            self.selection.remove(&path);
        }
    }

    /// Move a recursive search back to its pending debounce phase.
    pub(super) fn start_walk_phase(&mut self) {
        let Some(query) = self.query().filter(|query| !query.is_empty()).map(str::to_owned) else {
            return;
        };
        self.freeze_hits();
        self.search = Search::Open { query, scope: SearchScope::Recursive(SearchPhase::Pending) };
        self.rebuild_visible();
        self.bump_search_generation();
    }

    /// Restart a recursive walk after a change that can alter its hits.
    pub(super) fn schedule_search_if_recursive(&mut self) {
        let recursive = matches!(
            &self.search,
            Search::Open { query, scope: SearchScope::Recursive(_) } if !query.is_empty()
        );
        if !recursive {
            return;
        }
        self.freeze_hits();
        if let Search::Open { query, .. } = &self.search {
            let query = query.clone();
            self.search = Search::Open { query, scope: SearchScope::Recursive(SearchPhase::Pending) };
        }
        self.rebuild_visible();
        self.bump_search_generation();
    }

    /// Re-run a pending or ranking filter against the live listing.
    ///
    /// Each re-arm gets a fresh search generation, so a late result from the
    /// superseded debounce or rank job no longer matches the active token.
    pub(super) fn rearm_filter(&mut self) -> Effect {
        let phase = match &self.search {
            Search::Open { query, scope: SearchScope::Filter(phase) } if !query.is_empty() => *phase,
            Search::Closed | Search::Open { .. } => return Effect::None,
        };
        match phase {
            FilterPhase::Pending => Effect::ScheduleSearch { generation: self.bump_search_generation() },
            FilterPhase::Ranking { .. } => {
                let Some(entries) = self.ready_snapshot() else {
                    return Effect::None;
                };
                let listing_generation = self.generation;
                let generation = self.bump_search_generation();
                if let Search::Open { scope, .. } = &mut self.search {
                    *scope = SearchScope::Filter(FilterPhase::Ranking { listing_generation });
                }
                Effect::RankFilter { generation, listing_generation, entries }
            }
            FilterPhase::Ready => Effect::None,
        }
    }

    /// The walk effect for the current pending recursive search.
    pub(super) fn effect_after_search(&mut self) -> Effect {
        let Search::Open { query, scope: SearchScope::Recursive(SearchPhase::Pending) } = &self.search else {
            return Effect::None;
        };
        if query.is_empty() { Effect::None } else { Effect::ScheduleSearch { generation: self.search_generation } }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Browser, Effect, Event, FilterPhase, Focus, FocusMove, Location, Preferences, Search, SearchPhase, SearchScope,
        SortDirection, SortMode, ViewMode,
    };
    use crate::fs::listing::{Entry, EntryAccess, EntryKind};
    use crate::fs::search::{Rank, RankClass, SEARCH_RESULT_LIMIT, SearchHit, SearchOutcome};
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

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry {
            path: PathBuf::from(name),
            name: OsString::from(name),
            kind,
            access: EntryAccess::Unknown,
            size: None,
            modified: None,
            executable: false,
        }
    }

    fn hit(name: &str, kind: EntryKind, class: RankClass) -> SearchHit {
        SearchHit {
            entry: entry(name, kind),
            rank: Rank { class, start: 0, gaps: 0, ranges: std::iter::once(0..1).collect() },
        }
    }

    fn started(entries: Vec<Entry>) -> Browser {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let Effect::Load { generation, .. } = effect else {
            panic!("expected a load effect");
        };
        browser.transition(Event::ListingBatch { generation, entries, done: true });
        browser
    }

    /// Open a recursive search and start its walk phase without a worker.
    fn walking() -> (Browser, u64) {
        let mut browser = started(vec![entry("a", EntryKind::File)]);
        browser.transition(Event::OpenSearch { query: "needle".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        (browser, generation)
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

    fn walking_hits(browser: &Browser) -> (&[SearchHit], usize) {
        match browser.search() {
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { hits, visited }), .. } => {
                (hits, *visited)
            }
            other => panic!("expected a walking search, got {other:?}"),
        }
    }

    #[test]
    fn moving_focus_before_the_filter_rank_settles_still_opens_the_highlight() {
        let mut browser = started(vec![entry("cat-a", EntryKind::Directory), entry("cat-b", EntryKind::Directory)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(focused(&browser), PathBuf::from("cat-b"));

        assert_eq!(
            browser.transition(Event::ActivateSearch),
            Effect::Navigate { location: Location::Directory(PathBuf::from("cat-b")), selected: None }
        );
    }

    #[test]
    fn a_batch_paints_hits_mid_walk() {
        let (mut browser, generation) = walking();
        assert_eq!(walking_hits(&browser), (&[][..], 0));

        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![
                hit("tail-cat", EntryKind::File, RankClass::Substring),
                hit("cat-dir", EntryKind::Directory, RankClass::Prefix),
            ],
            visited: 41,
        });

        let (hits, visited) = walking_hits(&browser);
        assert_eq!(visited, 41, "the phase carries the visited count");
        assert_eq!(hits.len(), 2, "the phase carries the partial hits");
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("cat-dir"), PathBuf::from("tail-cat")],
            "a directory prefix paints before a file substring"
        );
    }

    #[test]
    fn a_later_batch_keeps_a_user_moved_focus_in_rank_order() {
        let (mut browser, generation) = walking();
        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![
                hit("x-first", EntryKind::File, RankClass::Prefix),
                hit("x-second", EntryKind::File, RankClass::Prefix),
            ],
            visited: 5,
        });
        browser.transition(Event::MoveFocus(FocusMove::Next));
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(focused(&browser), PathBuf::from("x-second"));

        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![hit("x-better", EntryKind::File, RankClass::Prefix)],
            visited: 9,
        });

        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("x-better"), PathBuf::from("x-first"), PathBuf::from("x-second")],
            "the batch re-sorts by rank"
        );
        assert_eq!(focused(&browser), PathBuf::from("x-second"), "the user's focus stays");
        assert_eq!(walking_hits(&browser).1, 9, "the visited count advances");
    }

    #[test]
    fn the_cap_keeps_the_best_ranks_across_batches() {
        let (mut browser, generation) = walking();
        let many: Vec<SearchHit> = (0..SEARCH_RESULT_LIMIT)
            .map(|index| hit(&format!("z{index:03}-needle"), EntryKind::File, RankClass::Substring))
            .collect();
        browser.transition(Event::SearchBatch { generation, hits: many, visited: 1 });
        assert_eq!(paths(&browser).len(), SEARCH_RESULT_LIMIT);

        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![hit("needle-first", EntryKind::File, RankClass::Prefix)],
            visited: 2,
        });

        let paths = paths(&browser);
        assert_eq!(paths.len(), SEARCH_RESULT_LIMIT, "the cap holds across batches");
        assert_eq!(paths[0], PathBuf::from("needle-first"), "a better late hit displaces the worst");
        assert!(!paths.contains(&PathBuf::from("z199-needle")), "the worst rank is dropped");
    }

    #[test]
    fn a_batch_after_ready_changes_nothing() {
        let (mut browser, generation) = walking();
        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![hit("one", EntryKind::File, RankClass::Prefix)],
            visited: 3,
        });
        browser.transition(Event::SearchLoaded {
            generation,
            outcome: SearchOutcome::Found(vec![hit("one", EntryKind::File, RankClass::Prefix)]),
        });
        let settled = browser.clone();

        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![hit("late", EntryKind::File, RankClass::Prefix)],
            visited: 99,
        });

        assert_eq!(browser, settled, "a hit cannot arrive after Ready");
    }

    #[test]
    fn a_stale_batch_changes_nothing() {
        let (mut browser, generation) = walking();
        let before = browser.clone();

        browser.transition(Event::SearchBatch {
            generation: generation.saturating_sub(1),
            hits: vec![hit("stale", EntryKind::File, RankClass::Prefix)],
            visited: 1,
        });

        assert_eq!(browser, before);
    }

    fn archive_entry(name: &str, inner: &str, kind: EntryKind) -> Entry {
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

    fn archive_browser(entries: Vec<Entry>) -> Browser {
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::new());
        let (mut browser, effect) = Browser::start(location, prefs());
        let Effect::Load { generation, .. } = effect else { panic!("expected load") };
        browser.transition(Event::ListingBatch { generation, entries, done: true });
        browser
    }

    #[test]
    fn activating_a_search_hit_inside_an_archive_keeps_member_semantics() {
        let dir = archive_entry("sub", "sub", EntryKind::Directory);
        let file = archive_entry("a.txt", "a.txt", EntryKind::File);
        let dir_path = dir.path.clone();
        let file_path = file.path.clone();
        let mut browser = archive_browser(vec![dir, file.clone()]);

        browser.transition(Event::OpenSearch { query: "sub".to_owned(), recursive: false });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        let listing = browser.listing_generation();
        browser.transition(Event::FilterRanked { generation, listing_generation: listing, paths: vec![dir_path] });
        assert_eq!(
            browser.transition(Event::ActivateSearch),
            Effect::Navigate {
                location: Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("sub")),
                selected: None,
            }
        );

        let mut browser = archive_browser(vec![file]);
        browser.transition(Event::OpenSearch { query: "a.txt".to_owned(), recursive: false });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        let listing = browser.listing_generation();
        browser.transition(Event::FilterRanked { generation, listing_generation: listing, paths: vec![file_path] });
        assert_eq!(
            browser.transition(Event::ActivateSearch),
            Effect::OpenArchiveMember { archive: PathBuf::from("/tmp/a.zip"), member: PathBuf::from("a.txt") }
        );
    }

    #[test]
    fn activating_before_the_rank_settles_also_keeps_archive_member_semantics() {
        let file = archive_entry("a.txt", "a.txt", EntryKind::File);
        let mut browser = archive_browser(vec![file]);
        browser.transition(Event::OpenSearch { query: "a.txt".to_owned(), recursive: false });

        assert_eq!(
            browser.transition(Event::ActivateSearch),
            Effect::OpenArchiveMember { archive: PathBuf::from("/tmp/a.zip"), member: PathBuf::from("a.txt") }
        );
    }

    #[test]
    fn replacing_a_walking_search_with_a_filter_keeps_the_list_visible() {
        let mut browser = started(vec![entry("cat.txt", EntryKind::File), entry("dog.txt", EntryKind::File)]);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: true });
        let generation = browser.search_generation();
        browser.transition(Event::SearchDue { generation });
        browser.transition(Event::SearchBatch {
            generation,
            hits: vec![hit("cat.txt", EntryKind::File, RankClass::Prefix)],
            visited: 1,
        });
        assert_eq!(paths(&browser), vec![PathBuf::from("cat.txt")], "the walk paints its hit");

        browser.transition(Event::ReplaceSearch { query: "dog".to_owned(), recursive: false });

        assert!(matches!(browser.search(), Search::Open { scope: SearchScope::Filter(FilterPhase::Pending), .. }));
        assert_eq!(
            paths(&browser),
            vec![PathBuf::from("cat.txt")],
            "the frozen hit stays visible while the filter ranks instead of blanking the list"
        );
    }
}
