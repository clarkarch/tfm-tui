//! Pure browser state for one directory.
//!
//! The browser owns location, listing phase, focus, selection, and plain
//! preferences. It imports no filesystem or `OpenTUI` code and returns typed
//! effects for the runtime to apply.
//!
//! ## States
//!
//! - `Loading` waits for a directory read with a focus request.
//! - `Ready` holds the sorted, visible entries.
//! - `Failed` holds a typed listing error.
//!
//! ## Events
//!
//! Workspace events navigate, refresh, move focus, change selection, open the
//! focused entry, toggle hidden files, sort, and zoom. Listing events complete
//! a load with a matching generation.
//!
//! ## Invariants
//!
//! - The focused path names a visible entry when the phase is `Ready`.
//! - Every selected path names an entry in the current listing.
//! - The generation matches the newest load request.
//! - Stale listing results change nothing.
//! - Navigation never keeps a selection from another directory.
//! - Hidden-file, sort, and refresh changes keep focus and selection by path.
//! - One owner applies every transition.

pub mod geometry;

use crate::fs::listing::{Entry, EntryKind, ListingError, SymlinkKind};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The current listing phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// A directory read is in flight.
    Loading {
        /// The focus to restore when the listing arrives.
        focus: FocusRequest,
    },
    /// The listing is ready to display.
    Ready {
        /// The sorted entries.
        entries: Vec<Entry>,
    },
    /// The directory read failed.
    Failed {
        /// The listing error.
        error: ListingError,
    },
}

/// Which entry to focus after a load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusRequest {
    /// Focus the first visible entry.
    None,
    /// Keep the current focused path when it is still visible.
    Preserve,
    /// Focus this path when it is visible.
    Path(PathBuf),
}

/// The focused entry and the anchor used for range selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    /// No entry is focused.
    None,
    /// An entry is focused.
    Entry {
        /// The focused path.
        path: PathBuf,
        /// The origin of a range selection.
        anchor: Option<PathBuf>,
    },
}

/// A change to the focused entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMove {
    /// Move one entry toward the start.
    Previous,
    /// Move one entry toward the end.
    Next,
    /// Focus the first entry.
    First,
    /// Focus the last entry.
    Last,
    /// Move by a page count supplied by the view.
    ByCount {
        /// The number of entries to move.
        count: usize,
        /// Whether to move backward.
        backwards: bool,
    },
}

/// A sort mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortMode {
    /// Sort by name.
    #[default]
    Name,
    /// Sort by size.
    Size,
    /// Sort by modification time.
    Modified,
    /// Sort by file type.
    Type,
}

impl SortMode {
    /// Parse a sort mode name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "name" => Some(Self::Name),
            "size" => Some(Self::Size),
            "modified" => Some(Self::Modified),
            "type" => Some(Self::Type),
            _ => None,
        }
    }

    /// The config name of this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Modified => "modified",
            Self::Type => "type",
        }
    }
}

/// A sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    /// Use the mode's natural direction.
    #[default]
    Ascending,
    /// Reverse the mode's natural direction.
    Descending,
}

impl SortDirection {
    /// Parse a sort direction name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "ascending" => Some(Self::Ascending),
            "descending" => Some(Self::Descending),
            _ => None,
        }
    }

    /// The config name of this direction.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "ascending",
            Self::Descending => "descending",
        }
    }
}

/// Plain browsing preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    /// Whether dotfiles are visible.
    pub show_hidden: bool,
    /// The active sort mode.
    pub sort: SortMode,
    /// The active sort direction.
    pub direction: SortDirection,
    /// The grid zoom level.
    pub zoom: i8,
}

/// An event that may change browser state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Move to another directory.
    Navigate {
        /// The new location.
        location: PathBuf,
        /// The entry to focus after loading.
        selected: Option<PathBuf>,
    },
    /// A directory read succeeded.
    ListingLoaded {
        /// The generation of the completed read.
        generation: u64,
        /// The entries from the read.
        entries: Vec<Entry>,
    },
    /// A directory read failed.
    ListingFailed {
        /// The generation of the failed read.
        generation: u64,
        /// The listing error.
        error: ListingError,
    },
    /// Move the focused entry.
    MoveFocus(FocusMove),
    /// Focus one entry without changing the selection.
    FocusPath {
        /// The entry to focus.
        path: PathBuf,
    },
    /// Focus one entry and select only it.
    Click {
        /// The clicked entry.
        path: PathBuf,
    },
    /// Toggle the focused entry's selection.
    ToggleSelection,
    /// Extend selection from the anchor to one entry.
    ExtendRange {
        /// The far end of the range.
        path: PathBuf,
    },
    /// Select every visible entry.
    SelectAll,
    /// Clear the selection.
    ClearSelection,
    /// Open the focused entry.
    OpenFocused,
    /// Move to the parent directory.
    GoToParent,
    /// Reload the current directory.
    Refresh,
    /// Show or hide dotfiles.
    ToggleHiddenFiles,
    /// Choose a sort mode.
    SetSort(SortMode),
    /// Reverse the sort direction.
    ReverseSort,
    /// Increase the grid zoom.
    ZoomIn,
    /// Decrease the grid zoom.
    ZoomOut,
}

/// An effect that the runtime applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Nothing to do.
    None,
    /// Read a directory.
    Load {
        /// The directory to read.
        location: PathBuf,
        /// The generation of this request.
        generation: u64,
    },
    /// Navigate to a directory.
    Navigate {
        /// The directory to open.
        location: PathBuf,
        /// The entry to focus after loading.
        selected: Option<PathBuf>,
    },
    /// Open a file through the desktop handler.
    OpenFile {
        /// The file to open.
        path: PathBuf,
    },
    /// Rebuild tiles for a new zoom level.
    ZoomChanged {
        /// The new zoom level.
        level: i8,
    },
}

/// The complete mutable browser state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    location: PathBuf,
    phase: Phase,
    focus: Focus,
    selection: BTreeSet<PathBuf>,
    generation: u64,
    preferences: Preferences,
}

impl Browser {
    /// Start browsing a directory with no selected entry.
    #[must_use]
    pub fn start(location: PathBuf, preferences: Preferences) -> (Self, Effect) {
        Self::start_with_selection(location, preferences, None)
    }

    /// Start browsing a directory and focus one selected entry.
    #[must_use]
    pub fn start_with_selection(
        location: PathBuf,
        preferences: Preferences,
        selected: Option<PathBuf>,
    ) -> (Self, Effect) {
        let focus = selected.map_or(FocusRequest::None, FocusRequest::Path);
        let generation = 1;
        let browser = Self {
            location,
            phase: Phase::Loading { focus },
            focus: Focus::None,
            selection: BTreeSet::new(),
            generation,
            preferences,
        };
        let effect = Effect::Load { location: browser.location.clone(), generation };
        (browser, effect)
    }

    /// Apply one event and return the effect to run.
    pub fn transition(&mut self, event: Event) -> Effect {
        match event {
            Event::Navigate { location, selected } => self.navigate(location, selected),
            Event::ListingLoaded { generation, entries } => self.listing_loaded(generation, entries),
            Event::ListingFailed { generation, error } => self.listing_failed(generation, error),
            Event::MoveFocus(move_) => self.move_focus(move_),
            Event::FocusPath { path } => self.focus_path(path),
            Event::Click { path } => self.click(path),
            Event::ToggleSelection => self.toggle_selection(),
            Event::ExtendRange { path } => self.extend_range(&path),
            Event::SelectAll => self.select_all(),
            Event::ClearSelection => self.clear_selection(),
            Event::OpenFocused => self.open_focused(),
            Event::GoToParent => self.go_to_parent(),
            Event::Refresh => self.refresh(),
            Event::ToggleHiddenFiles => self.toggle_hidden_files(),
            Event::SetSort(mode) => self.set_sort(mode),
            Event::ReverseSort => self.reverse_sort(),
            Event::ZoomIn => self.zoom(1),
            Event::ZoomOut => self.zoom(-1),
        }
    }

    /// The current directory.
    #[must_use]
    pub fn location(&self) -> &Path {
        &self.location
    }

    /// The current phase.
    #[must_use]
    pub const fn phase(&self) -> &Phase {
        &self.phase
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

    /// The entries that are currently visible, in display order.
    #[must_use]
    pub fn visible_entries(&self) -> Vec<&Entry> {
        match &self.phase {
            Phase::Ready { entries } => {
                entries.iter().filter(|entry| self.preferences.show_hidden || !is_hidden(entry)).collect()
            }
            Phase::Loading { .. } | Phase::Failed { .. } => Vec::new(),
        }
    }

    fn navigate(&mut self, location: PathBuf, selected: Option<PathBuf>) -> Effect {
        self.location = location;
        self.selection.clear();
        self.focus = Focus::None;
        self.generation = self.generation.saturating_add(1);
        let focus = selected.map_or(FocusRequest::None, FocusRequest::Path);
        self.phase = Phase::Loading { focus };
        Effect::Load { location: self.location.clone(), generation: self.generation }
    }

    fn listing_loaded(&mut self, generation: u64, mut entries: Vec<Entry>) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let request = match &self.phase {
            Phase::Loading { focus } => focus.clone(),
            Phase::Ready { .. } | Phase::Failed { .. } => FocusRequest::Preserve,
        };
        sort_entries(&mut entries, self.preferences);
        self.phase = Phase::Ready { entries };
        self.restore_focus(request);
        self.prune_selection();
        Effect::None
    }

    fn listing_failed(&mut self, generation: u64, error: ListingError) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        self.phase = Phase::Failed { error };
        Effect::None
    }

    fn refresh(&mut self) -> Effect {
        self.generation = self.generation.saturating_add(1);
        Effect::Load { location: self.location.clone(), generation: self.generation }
    }

    fn move_focus(&mut self, move_: FocusMove) -> Effect {
        let paths = self.visible_paths();
        if paths.is_empty() {
            return Effect::None;
        }
        let current = self.focused_path().and_then(|path| paths.iter().position(|candidate| *candidate == path));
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
        if let Some(path) = paths.get(next).cloned() {
            self.focus = Focus::Entry { path: path.clone(), anchor: Some(path) };
        }
        Effect::None
    }

    fn focus_path(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path) };
        Effect::None
    }

    fn click(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        self.selection.clear();
        self.selection.insert(path);
        Effect::None
    }

    fn toggle_selection(&mut self) -> Effect {
        if let Some(path) = self.focused_path() {
            toggle_set(&mut self.selection, path);
        }
        Effect::None
    }

    fn extend_range(&mut self, path: &Path) -> Effect {
        let paths = self.visible_paths();
        let Some(start) = self.selection_anchor().and_then(|anchor| paths.iter().position(|p| p == &anchor)) else {
            return Effect::None;
        };
        let Some(end) = paths.iter().position(|candidate| candidate.as_path() == path) else {
            return Effect::None;
        };
        let (low, high) = if start <= end { (start, end) } else { (end, start) };
        for candidate in paths.iter().take(high + 1).skip(low) {
            self.selection.insert(candidate.clone());
        }
        Effect::None
    }

    fn select_all(&mut self) -> Effect {
        for path in self.visible_paths() {
            self.selection.insert(path);
        }
        Effect::None
    }

    fn clear_selection(&mut self) -> Effect {
        self.selection.clear();
        Effect::None
    }

    fn open_focused(&mut self) -> Effect {
        let Some(path) = self.focused_path() else {
            return Effect::None;
        };
        let kind = self.entries().iter().find(|entry| entry.path == path).map(|entry| entry.kind);
        match kind {
            Some(EntryKind::Directory | EntryKind::Symlink(_)) => {
                Effect::Navigate { location: path.clone(), selected: None }
            }
            Some(_) => Effect::OpenFile { path },
            None => Effect::None,
        }
    }

    fn go_to_parent(&mut self) -> Effect {
        let Some(parent) = self.location.parent() else {
            return Effect::None;
        };
        let selected = self.location.file_name().map(PathBuf::from);
        Effect::Navigate { location: parent.to_owned(), selected }
    }

    fn toggle_hidden_files(&mut self) -> Effect {
        self.preferences.show_hidden = !self.preferences.show_hidden;
        self.restore_focus(FocusRequest::Preserve);
        self.prune_selection();
        Effect::None
    }

    fn set_sort(&mut self, mode: SortMode) -> Effect {
        self.preferences.sort = mode;
        self.resort();
        Effect::None
    }

    fn reverse_sort(&mut self) -> Effect {
        self.preferences.direction = match self.preferences.direction {
            SortDirection::Ascending => SortDirection::Descending,
            SortDirection::Descending => SortDirection::Ascending,
        };
        self.resort();
        Effect::None
    }

    fn zoom(&mut self, delta: i8) -> Effect {
        let level = (self.preferences.zoom + delta).clamp(-2, 4);
        if level == self.preferences.zoom {
            return Effect::None;
        }
        self.preferences.zoom = level;
        Effect::ZoomChanged { level }
    }

    fn resort(&mut self) {
        if let Phase::Ready { entries } = &mut self.phase {
            sort_entries(entries, self.preferences);
        }
    }

    fn restore_focus(&mut self, request: FocusRequest) {
        let paths = self.visible_paths();
        let selected = match request {
            FocusRequest::None => paths.first().cloned(),
            FocusRequest::Preserve => self.focused_path().filter(|path| paths.contains(path)).or_else(|| {
                self.selection_anchor().filter(|path| paths.contains(path)).or_else(|| paths.first().cloned())
            }),
            FocusRequest::Path(path) => paths.iter().find(|candidate| **candidate == path).cloned(),
        };
        self.focus = selected.map_or(Focus::None, |path| Focus::Entry { path, anchor: None });
    }

    fn prune_selection(&mut self) {
        let paths = self.visible_paths();
        self.selection.retain(|path| paths.contains(path));
    }

    fn entries(&self) -> Vec<&Entry> {
        self.visible_entries()
    }

    fn visible_paths(&self) -> Vec<PathBuf> {
        self.visible_entries().iter().map(|entry| entry.path.clone()).collect()
    }

    fn focused_path(&self) -> Option<PathBuf> {
        match &self.focus {
            Focus::None => None,
            Focus::Entry { path, .. } => Some(path.clone()),
        }
    }

    fn selection_anchor(&self) -> Option<PathBuf> {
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

fn is_hidden(entry: &Entry) -> bool {
    entry.name.as_bytes().first() == Some(&b'.')
}

fn kind_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => 0,
        EntryKind::File | EntryKind::Symlink(_) => 1,
        EntryKind::Other => 2,
    }
}

fn sort_entries(entries: &mut [Entry], preferences: Preferences) {
    let descending = match preferences.sort {
        SortMode::Name | SortMode::Type => false,
        SortMode::Size | SortMode::Modified => true,
    } ^ (preferences.direction == SortDirection::Descending);
    entries.sort_by(|left, right| {
        let left_dir = kind_rank(left.kind);
        let right_dir = kind_rank(right.kind);
        let primary = left_dir.cmp(&right_dir);
        if primary != Ordering::Equal {
            return primary;
        }
        let secondary = match preferences.sort {
            SortMode::Name => left.name.as_bytes().cmp(right.name.as_bytes()),
            SortMode::Size => left.size.cmp(&right.size),
            SortMode::Modified => left.modified.cmp(&right.modified),
            SortMode::Type => left_dir.cmp(&right_dir),
        };
        let secondary = if descending { secondary.reverse() } else { secondary };
        if secondary != Ordering::Equal {
            return secondary;
        }
        left.name.as_bytes().cmp(right.name.as_bytes())
    });
}

#[cfg(test)]
mod tests {
    use super::{
        Browser, Effect, EntryKind, Event, Focus, FocusMove, FocusRequest, Phase, Preferences, SortDirection, SortMode,
    };
    use crate::fs::listing::{Entry, ListingError};
    use rustix::io::Errno;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn prefs() -> Preferences {
        Preferences { show_hidden: false, sort: SortMode::Name, direction: SortDirection::Ascending, zoom: 0 }
    }

    fn entry(name: &str, kind: EntryKind, size: Option<u64>) -> Entry {
        Entry { path: PathBuf::from(name), name: OsString::from(name), kind, size, modified: None }
    }

    fn started(entries: Vec<Entry>) -> Browser {
        let (mut browser, effect) = Browser::start(PathBuf::from("/dir"), prefs());
        assert!(matches!(effect, Effect::Load { .. }));
        let generation = match effect {
            Effect::Load { generation, .. } => generation,
            other => panic!("unexpected effect {other:?}"),
        };
        browser.transition(Event::ListingLoaded { generation, entries });
        browser
    }

    fn paths(browser: &Browser) -> Vec<PathBuf> {
        browser.visible_entries().iter().map(|entry| entry.path.clone()).collect()
    }

    fn generation_of(effect: &Effect) -> u64 {
        match effect {
            Effect::Load { generation, .. } => *generation,
            other => panic!("expected a load effect, got {other:?}"),
        }
    }

    #[test]
    fn starts_loading_and_requests_the_first_directory() {
        let (browser, effect) = Browser::start(PathBuf::from("/dir"), prefs());

        assert!(matches!(browser.phase(), Phase::Loading { .. }));
        assert_eq!(browser.location(), Path::new("/dir"));
        assert_eq!(generation_of(&effect), 1);
    }

    #[test]
    fn a_current_load_moves_to_ready() {
        let browser = started(vec![entry("a", EntryKind::File, None)]);

        assert!(matches!(browser.phase(), Phase::Ready { .. }));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
    }

    #[test]
    fn stale_success_and_failure_are_ignored() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        let before = browser.clone();

        assert_eq!(browser.transition(Event::ListingLoaded { generation: 0, entries: Vec::new() }), Effect::None);
        assert_eq!(browser, before);
        let error = ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS };
        assert_eq!(browser.transition(Event::ListingFailed { generation: 0, error }), Effect::None);
        assert_eq!(browser, before);
    }

    #[test]
    fn a_current_failure_enters_failed() {
        let (mut browser, effect) = Browser::start(PathBuf::from("/dir"), prefs());
        let generation = generation_of(&effect);
        let error = ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS };

        browser.transition(Event::ListingFailed { generation, error: error.clone() });

        assert_eq!(browser.phase(), &Phase::Failed { error });
    }

    #[test]
    fn navigation_clears_selection_and_requests_a_load() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::ToggleSelection);

        let effect = browser
            .transition(Event::Navigate { location: PathBuf::from("/other"), selected: Some(PathBuf::from("b")) });

        assert!(browser.selection().is_empty());
        assert!(
            matches!(browser.phase(), Phase::Loading { focus: FocusRequest::Path(path) } if path.as_os_str() == "b")
        );
        assert_eq!(generation_of(&effect), 2);
    }

    #[test]
    fn refresh_keeps_focus_and_selection_by_path() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::MoveFocus(FocusMove::Next));
        browser.transition(Event::ToggleSelection);
        let generation = generation_of(&browser.transition(Event::Refresh));

        browser.transition(Event::ListingLoaded {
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

        browser.transition(Event::ListingLoaded { generation, entries: vec![entry("a", EntryKind::File, None)] });

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert_eq!(browser.selection().len(), 1);
    }

    #[test]
    fn focus_moves_and_clamps_at_both_ends() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("b"), anchor: Some(PathBuf::from("b")) });
        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("b"), anchor: Some(PathBuf::from("b")) });
        browser.transition(Event::MoveFocus(FocusMove::Previous));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: Some(PathBuf::from("a")) });
        browser.transition(Event::MoveFocus(FocusMove::Previous));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: Some(PathBuf::from("a")) });
    }

    #[test]
    fn page_moves_clamp_to_the_list() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        browser.transition(Event::MoveFocus(FocusMove::ByCount { count: 50, backwards: false }));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("b"), anchor: Some(PathBuf::from("b")) });
        browser.transition(Event::MoveFocus(FocusMove::ByCount { count: 50, backwards: true }));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: Some(PathBuf::from("a")) });
    }

    #[test]
    fn range_extension_uses_the_anchor() {
        let mut browser = started(vec![
            entry("a", EntryKind::File, None),
            entry("b", EntryKind::File, None),
            entry("c", EntryKind::File, None),
        ]);
        browser.transition(Event::MoveFocus(FocusMove::Next));
        browser.transition(Event::MoveFocus(FocusMove::Next));

        browser.transition(Event::ExtendRange { path: PathBuf::from("a") });

        assert_eq!(browser.selection().len(), 3);
    }

    #[test]
    fn toggling_and_selecting_all_work_on_visible_entries() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);

        browser.transition(Event::ToggleSelection);
        assert_eq!(browser.selection().len(), 1);
        browser.transition(Event::SelectAll);
        assert_eq!(browser.selection().len(), 2);
        browser.transition(Event::ClearSelection);
        assert!(browser.selection().is_empty());
    }

    #[test]
    fn opening_a_directory_navigates_and_opening_a_file_returns_an_effect() {
        let mut browser = started(vec![entry("dir", EntryKind::Directory, None), entry("file", EntryKind::File, None)]);
        assert_eq!(
            browser.transition(Event::OpenFocused),
            Effect::Navigate { location: PathBuf::from("dir"), selected: None }
        );

        browser.transition(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.transition(Event::OpenFocused), Effect::OpenFile { path: PathBuf::from("file") });
    }

    #[test]
    fn going_to_parent_selects_the_current_directory() {
        let mut browser = started(Vec::new());

        assert_eq!(
            browser.transition(Event::GoToParent),
            Effect::Navigate { location: PathBuf::from("/"), selected: Some(PathBuf::from("dir")) }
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
        assert_eq!(
            browser.focus(),
            &Focus::Entry { path: PathBuf::from(".hidden"), anchor: Some(PathBuf::from(".hidden")) }
        );

        browser.transition(Event::ToggleHiddenFiles);

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("show"), anchor: None });
    }

    #[test]
    fn sorting_keeps_focus_and_folders_first() {
        let mut browser = started(vec![
            entry("z", EntryKind::File, Some(1)),
            entry("b", EntryKind::Directory, None),
            entry("a", EntryKind::File, Some(9)),
        ]);
        browser.transition(Event::MoveFocus(FocusMove::Last));
        let focused = browser.focus().clone();

        browser.transition(Event::SetSort(SortMode::Name));

        assert_eq!(browser.focus(), &focused);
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
    }

    #[test]
    fn zoom_changes_one_level_and_clamps() {
        let mut browser = started(Vec::new());

        assert_eq!(browser.transition(Event::ZoomIn), Effect::ZoomChanged { level: 1 });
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
}
