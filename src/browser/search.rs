//! Search activation: choosing the entry an Enter opens.
//!
//! Invariants: a settled hit list opens the focused hit, so an arrow move
//! trumps the top rank. An unsettled list falls back to the live query's
//! ranking, best directory first, then best file.

use super::{
    Browser, Effect, EntryKind, FilterPhase, FocusRequest, Location, Search, SearchPhase, SearchScope, SymlinkKind,
    rank_filtered,
};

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
}
