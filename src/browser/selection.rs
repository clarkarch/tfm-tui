//! Focus movement, selection, and the visibility repair shared by the browser.
//!
//! Focus and selection always come from the same visible projection: an arrow
//! move selects the focused entry, a range move keeps its anchor, and a
//! restore prefers a visible path before falling back to the requested focus.

use super::{Browser, Effect, Focus, FocusMove, FocusRequest, Phase};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

impl Browser {
    pub(super) fn move_focus(&mut self, move_: FocusMove, extend: bool) -> Effect {
        let (path, anchor, range) = {
            let paths = self.visible_paths();
            if paths.is_empty() {
                return Effect::None;
            }
            let current =
                self.focused_path().and_then(|path| paths.iter().position(|candidate| *candidate == path.as_path()));
            let next = match (current, move_) {
                (_, FocusMove::Last) => paths.len().saturating_sub(1),
                (Some(index), FocusMove::Previous) => index.saturating_sub(1),
                (Some(index), FocusMove::Next) => (index + 1).min(paths.len().saturating_sub(1)),
                (Some(index), FocusMove::ByCount { count, backwards: true }) => index.saturating_sub(count),
                (Some(index), FocusMove::ByCount { count, backwards: false }) => {
                    (index + count).min(paths.len().saturating_sub(1))
                }
                (_, FocusMove::First) | (None, FocusMove::Previous | FocusMove::Next | FocusMove::ByCount { .. }) => 0,
            };
            let Some(path) = paths.get(next).map(|path| path.to_path_buf()) else {
                return Effect::None;
            };
            if current == Some(next) {
                // A clamped move changes nothing, as the old tfm did.
                return Effect::None;
            }
            if extend {
                let anchor = self
                    .selection_anchor()
                    .filter(|anchor| paths.contains(&anchor.as_path()))
                    .unwrap_or_else(|| path.clone());
                let range = range_paths(&paths, &anchor, &path);
                (path, anchor, Some(range))
            } else {
                (path.clone(), path, None)
            }
        };
        self.selection.clear();
        match range {
            Some(range) => self.selection.extend(range),
            None => {
                self.selection.insert(path.clone());
            }
        }
        self.focus = Focus::Entry { path, anchor: Some(anchor) };
        Effect::None
    }

    pub(super) fn click(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        self.selection.clear();
        self.selection.insert(path);
        Effect::None
    }

    pub(super) fn focus_at(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path) };
        Effect::None
    }

    pub(super) fn context_click(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        if !self.selection.contains(&path) {
            self.selection.clear();
            self.selection.insert(path);
        }
        Effect::None
    }

    pub(super) fn set_selection(&mut self, paths: Vec<PathBuf>) -> Effect {
        if matches!(self.phase, Phase::Ready { .. }) && self.rollback.is_none() {
            self.apply_selection(paths);
        } else {
            // The caller selects destination paths that the next listing will
            // carry, so wait for it instead of dropping them against the old
            // (or missing) projection.
            self.pending_selection = Some(paths);
        }
        Effect::None
    }

    /// Replace the selection with the paths visible in the ready listing and
    /// focus the first one. Hidden and filtered-out entries are dropped so the
    /// selection stays the visible projection.
    pub(super) fn apply_selection(&mut self, paths: Vec<PathBuf>) {
        if !matches!(self.phase, Phase::Ready { .. }) {
            self.selection.clear();
            self.focus = Focus::None;
            return;
        }
        let visible: Vec<PathBuf> = self.visible_entries().iter().map(|entry| entry.path.clone()).collect();
        self.selection.clear();
        let mut focused = None;
        for path in paths {
            if visible.contains(&path) {
                if focused.is_none() {
                    focused = Some(path.clone());
                }
                self.selection.insert(path);
            }
        }
        self.focus = focused.map_or(Focus::None, |path| Focus::Entry { path: path.clone(), anchor: Some(path) });
    }

    pub(super) fn toggle_at(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        toggle_set(&mut self.selection, path);
        Effect::None
    }

    pub(super) fn range_to(&mut self, path: PathBuf) -> Effect {
        let (anchor, range) = {
            let paths = self.visible_paths();
            if !paths.contains(&path.as_path()) {
                return Effect::None;
            }
            let anchor = self
                .selection_anchor()
                .filter(|anchor| paths.contains(&anchor.as_path()))
                .unwrap_or_else(|| path.clone());
            let range = range_paths(&paths, &anchor, &path);
            (anchor, range)
        };
        self.selection.clear();
        self.selection.extend(range);
        self.focus = Focus::Entry { path, anchor: Some(anchor) };
        Effect::None
    }

    pub(super) fn toggle_selection(&mut self) -> Effect {
        if let Some(path) = self.focused_path() {
            toggle_set(&mut self.selection, path);
        }
        Effect::None
    }

    pub(super) fn select_all(&mut self) -> Effect {
        let paths: Vec<PathBuf> = self.visible_paths().iter().map(|path| path.to_path_buf()).collect();
        self.selection.extend(paths);
        Effect::None
    }

    pub(super) fn invert_selection(&mut self) -> Effect {
        let paths: Vec<PathBuf> = self.visible_paths().iter().map(|path| path.to_path_buf()).collect();
        for path in paths {
            toggle_set(&mut self.selection, path);
        }
        Effect::None
    }

    pub(super) fn clear_selection(&mut self) -> Effect {
        self.selection.clear();
        Effect::None
    }

    pub(super) fn empty_area_click(&mut self) -> Effect {
        self.selection.clear();
        self.focus = Focus::None;
        Effect::None
    }

    pub(super) fn restore_focus(&mut self, request: FocusRequest) {
        let (selected, select) = {
            let paths = self.visible_paths();
            let first = || paths.first().map(|path| path.to_path_buf());
            let visible = |path: &Path| paths.contains(&path);
            match request {
                FocusRequest::First => (first(), None),
                FocusRequest::Skip => (None, None),
                FocusRequest::Preserve => (
                    self.focused_path()
                        .filter(|path| visible(path))
                        .or_else(|| self.selection_anchor().filter(|path| visible(path)))
                        .or_else(first),
                    None,
                ),
                FocusRequest::Path(path) => {
                    (paths.iter().find(|candidate| **candidate == path.as_path()).map(|path| path.to_path_buf()), None)
                }
                FocusRequest::PathAndSelect(path) => {
                    let found =
                        paths.iter().find(|candidate| **candidate == path.as_path()).map(|path| path.to_path_buf());
                    (found.clone(), found)
                }
            }
        };
        if let Some(path) = select {
            self.selection.clear();
            self.selection.insert(path);
        }
        self.focus = selected.map_or(Focus::None, |path| Focus::Entry { path, anchor: None });
    }

    pub(super) fn prune_selection(&mut self) {
        let stale: Vec<PathBuf> = {
            let paths = self.visible_paths();
            self.selection.iter().filter(|path| !paths.contains(&path.as_path())).cloned().collect()
        };
        for path in stale {
            self.selection.remove(&path);
        }
    }

    pub(super) fn visible_paths(&self) -> Vec<&Path> {
        self.visible_entries().iter().map(|entry| entry.path.as_path()).collect()
    }

    pub(super) fn focused_path(&self) -> Option<PathBuf> {
        match &self.focus {
            Focus::None => None,
            Focus::Entry { path, .. } => Some(path.clone()),
        }
    }

    pub(super) fn selection_anchor(&self) -> Option<PathBuf> {
        match &self.focus {
            Focus::None => None,
            Focus::Entry { anchor, .. } => anchor.clone().or_else(|| self.focused_path()),
        }
    }
}

fn toggle_set(set: &mut BTreeSet<PathBuf>, path: PathBuf) {
    if !set.remove(&path) {
        set.insert(path);
    }
}

/// The visible paths from `anchor` to `end`, inclusive, in display order.
///
/// A missing endpoint yields no range. The paths are borrowed from the listing
/// and only the selected range is cloned into the owned selection set.
fn range_paths(paths: &[&Path], anchor: &Path, end: &Path) -> Vec<PathBuf> {
    let Some(start) = paths.iter().position(|candidate| *candidate == anchor) else {
        return Vec::new();
    };
    let Some(stop) = paths.iter().position(|candidate| *candidate == end) else {
        return Vec::new();
    };
    let (low, high) = if start <= stop { (start, stop) } else { (stop, start) };
    paths.get(low..=high).unwrap_or_default().iter().map(|path| path.to_path_buf()).collect()
}
