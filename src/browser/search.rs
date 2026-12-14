//! Search activation and streamed recursive hits.
//!
//! Invariants: a settled hit list opens the focused hit, so an arrow move
//! trumps the top rank. An unsettled list falls back to the live query's
//! ranking, best directory first, then best file. A hit batch appends, sorts,
//! and caps in place, and never steals a focus the user moved while it was
//! visible.

use super::{
    Browser, Effect, EntryKind, FilterPhase, FocusRequest, Location, Search, SearchHit, SearchOutcome, SearchPhase,
    SearchScope, SymlinkKind, compare_search_hits, rank_filtered,
};
use crate::fs::search::SEARCH_RESULT_LIMIT;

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
                let first_file = indices.iter().find_map(|index| {
                    let entry = entries.get(*index)?;
                    (!entry.is_directory()).then(|| (entry.path.clone(), entry.kind))
                });
                let first_directory = indices.iter().find_map(|index| {
                    let entry = entries.get(*index)?;
                    entry.is_directory().then(|| (entry.path.clone(), entry.kind))
                });
                first_directory.or(first_file)
            } else {
                let chosen = self.visible_entries().into_iter().find(|entry| {
                    matches!(entry.kind, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory))
                });
                chosen
                    .or_else(|| self.visible_entries().into_iter().next())
                    .map(|entry| (entry.path.clone(), entry.kind))
            }
        });
        self.close_search_scope();
        match chosen {
            Some((path, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory))) => {
                self.restore_focus(FocusRequest::Preserve);
                Effect::Navigate { location: Location::Directory(path), selected: None }
            }
            Some((path, _)) => {
                self.restore_focus(FocusRequest::Preserve);
                Effect::OpenFile { path }
            }
            None => {
                self.restore_focus(FocusRequest::First);
                Effect::None
            }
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

#[cfg(test)]
mod tests {
    use super::super::{
        Browser, Effect, Event, Focus, FocusMove, Location, Preferences, Search, SearchPhase, SearchScope,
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
}
