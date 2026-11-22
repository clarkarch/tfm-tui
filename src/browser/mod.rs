//! Pure browser state for one directory.
//!
//! The browser owns location, listing phase, focus, selection, view mode, and
//! plain preferences. It imports no filesystem or `OpenTUI` code and returns
//! typed effects for the runtime to apply.
//!
//! ## States
//!
//! - `Loading` waits for a directory read with a focus request.
//! - `Ready` holds the sorted entries, hidden ones included.
//! - `Failed` holds a typed listing error.
//!
//! ## Events
//!
//! Workspace events navigate, refresh, move focus, change selection, open the
//! focused entry, toggle hidden files, switch views, sort, and zoom. Listing
//! events complete a load with a matching generation.
//!
//! ## Invariants
//!
//! - The focused path names a visible entry when the phase is `Ready`.
//! - Every selected path names a visible entry.
//! - Arrow moves select the focused entry and re-anchor the range origin.
//! - Range moves keep the anchor and select the range from it to the focus.
//! - The generation matches the newest load request; stale results change nothing.
//! - Navigation never keeps a selection from another directory.
//! - An empty-area click leaves no selection and no focus highlight.
//! - Hidden-file, sort, and refresh changes keep focus and selection by path.
//! - One owner applies every transition.

pub mod geometry;
pub mod history;

use crate::fs::listing::{Entry, EntryKind, ListingError, SymlinkKind};
use crate::fs::location::Location;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The file presentation shown in the browser area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    /// Icon tiles with centered labels.
    #[default]
    Grid,
    /// Compact rows with name, size, and modified time.
    List,
}

impl ViewMode {
    /// Parse a view mode name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "grid" => Some(Self::Grid),
            "list" => Some(Self::List),
            _ => None,
        }
    }

    /// The config name of this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
        }
    }

    /// The other mode.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Grid => Self::List,
            Self::List => Self::Grid,
        }
    }
}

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
        /// The sorted entries, hidden ones included.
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
    /// Focus and select this path when it is visible.
    PathAndSelect(PathBuf),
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
    /// The active file view.
    pub view: ViewMode,
}

/// An event that may change browser state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Move to another location.
    Navigate {
        /// The new location.
        location: Location,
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
    /// Move the focused entry and select it.
    MoveFocus(FocusMove),
    /// Move the focused entry and extend the selection from the anchor.
    ExtendFocus(FocusMove),
    /// Focus one entry and select only it.
    Click {
        /// The clicked entry.
        path: PathBuf,
    },
    /// Focus one entry and toggle its selection membership.
    ToggleAt {
        /// The clicked entry.
        path: PathBuf,
    },
    /// Focus one entry and select the range from the anchor to it.
    RangeTo {
        /// The far end of the range.
        path: PathBuf,
    },
    /// Toggle the focused entry's selection.
    ToggleSelection,
    /// Select every visible entry.
    SelectAll,
    /// Click on empty area: clear the selection and the focus highlight.
    EmptyAreaClick,
    /// Open the focused entry.
    OpenFocused,
    /// Move to the parent directory.
    GoToParent,
    /// Reload the current directory.
    Refresh,
    /// Show or hide dotfiles.
    ToggleHiddenFiles,
    /// Switch grid and list view.
    ToggleView,
    /// Adopt one file view, as a keymap preset implies.
    SetView(ViewMode),
    /// Replace every preference, keeping focus and selection by path.
    ResetPreferences(Preferences),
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
    /// Read one location.
    Load {
        /// The location to read.
        location: Location,
        /// The generation of this request.
        generation: u64,
    },
    /// Navigate to a location.
    Navigate {
        /// The location to open.
        location: Location,
        /// The entry to focus after loading.
        selected: Option<PathBuf>,
    },
    /// Leave a virtual place for the home directory.
    GoHome,
    /// Open a file through the desktop handler.
    OpenFile {
        /// The file to open.
        path: PathBuf,
    },
    /// The focused entry cannot be opened.
    CannotOpen {
        /// The entry that cannot be opened.
        path: PathBuf,
    },
}

/// The complete mutable browser state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    location: Location,
    phase: Phase,
    focus: Focus,
    selection: BTreeSet<PathBuf>,
    generation: u64,
    preferences: Preferences,
}

impl Browser {
    /// Start browsing a directory with no selected entry.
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
        let focus = selected.map_or(FocusRequest::None, FocusRequest::PathAndSelect);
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
            Event::MoveFocus(move_) => self.move_focus(move_, false),
            Event::ExtendFocus(move_) => self.move_focus(move_, true),
            Event::Click { path } => self.click(path),
            Event::ToggleAt { path } => self.toggle_at(path),
            Event::RangeTo { path } => self.range_to(path),
            Event::ToggleSelection => self.toggle_selection(),
            Event::SelectAll => self.select_all(),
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
            Event::ResetPreferences(preferences) => self.reset_preferences(preferences),
            Event::SetSort(mode) => self.set_sort(mode),
            Event::ReverseSort => self.reverse_sort(),
            Event::ZoomIn => self.zoom(1),
            Event::ZoomOut => self.zoom(-1),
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

    fn navigate(&mut self, location: Location, selected: Option<PathBuf>) -> Effect {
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

    fn move_focus(&mut self, move_: FocusMove, extend: bool) -> Effect {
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
        let Some(path) = paths.get(next).cloned() else {
            return Effect::None;
        };
        if current == Some(next) {
            // A clamped move changes nothing, as the old tfm did.
            return Effect::None;
        }
        if extend {
            let anchor =
                self.selection_anchor().filter(|anchor| paths.contains(anchor)).unwrap_or_else(|| path.clone());
            self.select_range(&paths, &anchor, &path);
            self.focus = Focus::Entry { path, anchor: Some(anchor) };
        } else {
            self.selection.clear();
            self.selection.insert(path.clone());
            self.focus = Focus::Entry { path: path.clone(), anchor: Some(path) };
        }
        Effect::None
    }

    fn click(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        self.selection.clear();
        self.selection.insert(path);
        Effect::None
    }

    fn toggle_at(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        toggle_set(&mut self.selection, path);
        Effect::None
    }

    fn range_to(&mut self, path: PathBuf) -> Effect {
        let paths = self.visible_paths();
        if !paths.contains(&path) {
            return Effect::None;
        }
        let anchor = self.selection_anchor().filter(|anchor| paths.contains(anchor)).unwrap_or_else(|| path.clone());
        self.select_range(&paths, &anchor, &path);
        self.focus = Focus::Entry { path, anchor: Some(anchor) };
        Effect::None
    }

    fn select_range(&mut self, paths: &[PathBuf], anchor: &Path, end: &Path) {
        let Some(start) = paths.iter().position(|candidate| candidate == anchor) else {
            return;
        };
        let Some(stop) = paths.iter().position(|candidate| candidate == end) else {
            return;
        };
        let (low, high) = if start <= stop { (start, stop) } else { (stop, start) };
        self.selection.clear();
        for candidate in paths.iter().take(high + 1).skip(low) {
            self.selection.insert(candidate.clone());
        }
    }

    fn toggle_selection(&mut self) -> Effect {
        if let Some(path) = self.focused_path() {
            toggle_set(&mut self.selection, path);
        }
        Effect::None
    }

    fn select_all(&mut self) -> Effect {
        for path in self.visible_paths() {
            self.selection.insert(path);
        }
        Effect::None
    }

    fn empty_area_click(&mut self) -> Effect {
        self.selection.clear();
        self.focus = Focus::None;
        Effect::None
    }

    fn open_focused(&mut self) -> Effect {
        let Some(path) = self.focused_path() else {
            return Effect::None;
        };
        let kind = self.visible_entries().iter().find(|entry| entry.path == path).map(|entry| entry.kind);
        match kind {
            Some(EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory)) => {
                Effect::Navigate { location: Location::Directory(path.clone()), selected: None }
            }
            Some(EntryKind::File | EntryKind::Symlink(SymlinkKind::File)) => Effect::OpenFile { path },
            Some(EntryKind::Symlink(SymlinkKind::Missing | SymlinkKind::Other) | EntryKind::Other) => {
                Effect::CannotOpen { path }
            }
            None => Effect::None,
        }
    }

    fn go_to_parent(&mut self) -> Effect {
        // A virtual place has no filesystem parent; the old tfm went home.
        let Location::Directory(path) = &self.location else {
            return Effect::GoHome;
        };
        let Some(parent) = path.parent() else {
            return Effect::None;
        };
        let selected = path.file_name().map(PathBuf::from);
        Effect::Navigate { location: Location::Directory(parent.to_owned()), selected }
    }

    fn toggle_hidden_files(&mut self) -> Effect {
        self.preferences.show_hidden = !self.preferences.show_hidden;
        self.restore_focus(FocusRequest::Preserve);
        self.prune_selection();
        Effect::None
    }

    fn toggle_view(&mut self) -> Effect {
        self.preferences.view = self.preferences.view.toggled();
        Effect::None
    }

    fn reset_preferences(&mut self, preferences: Preferences) -> Effect {
        self.preferences = preferences;
        self.resort();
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
        self.preferences.zoom = (self.preferences.zoom + delta).clamp(-2, 4);
        Effect::None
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
            FocusRequest::PathAndSelect(path) => {
                let found = paths.iter().find(|candidate| **candidate == path).cloned();
                if let Some(path) = &found {
                    self.selection.clear();
                    self.selection.insert(path.clone());
                }
                found
            }
        };
        self.focus = selected.map_or(Focus::None, |path| Focus::Entry { path, anchor: None });
    }

    fn prune_selection(&mut self) {
        let paths = self.visible_paths();
        self.selection.retain(|path| paths.contains(path));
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
            SortMode::Type => left
                .path
                .extension()
                .map(std::ffi::OsStr::to_ascii_lowercase)
                .cmp(&right.path.extension().map(std::ffi::OsStr::to_ascii_lowercase)),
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
        Browser, Effect, EntryKind, Event, Focus, FocusMove, FocusRequest, Location, Phase, Preferences, SortDirection,
        SortMode, SymlinkKind, ViewMode,
    };
    use crate::fs::listing::{Entry, ListingError};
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
        Entry { path: PathBuf::from(name), name: OsString::from(name), kind, size, modified: None }
    }

    fn started(entries: Vec<Entry>) -> Browser {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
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
    fn a_current_load_moves_to_ready() {
        let browser = started(vec![entry("a", EntryKind::File, None)]);

        assert!(matches!(browser.phase(), Phase::Ready { .. }));
        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert!(browser.selection().is_empty(), "a plain load focuses without selecting");
    }

    #[test]
    fn a_launch_selection_focuses_and_selects_the_file() {
        let (mut browser, effect) = Browser::start_with_selection(
            Location::Directory(PathBuf::from("/dir")),
            prefs(),
            Some(PathBuf::from("b")),
        );
        let generation = generation_of(&effect);

        browser.transition(Event::ListingLoaded {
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

        assert_eq!(browser.transition(Event::ListingLoaded { generation: 0, entries: Vec::new() }), Effect::None);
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
            matches!(browser.phase(), Phase::Loading { focus: FocusRequest::Path(path) } if path.as_os_str() == "b")
        );
        assert_eq!(generation_of(&effect), 2);
    }

    #[test]
    fn refresh_keeps_focus_and_selection_by_path() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        browser.transition(Event::MoveFocus(FocusMove::Next));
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
                selected: Some(PathBuf::from("dir"))
            }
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
}
