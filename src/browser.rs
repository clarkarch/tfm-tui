//! Keep browser behavior in one pure state machine.
//!
//! The browser owns the current location, listing phase, focus, selection,
//! preferences, and load generation. It never reads the filesystem and never
//! touches `OpenTUI`.
//!
//! Its states are [`Phase::Loading`], [`Phase::Ready`], and [`Phase::Failed`].
//! Its events are [`Event`]. Its effects are [`Effect`]. [`Browser::apply`] is
//! the only transition owner.
//!
//! Keep these invariants:
//!
//! - A focused path names a visible entry while the phase is `Ready`.
//! - Every selected path names an entry in the current listing.
//! - A stale listing result never changes the state.
//! - Navigation never keeps a selection from another directory.
//! - Sorting and hidden-file changes preserve focus by path.
//! - Every load effect carries the newest generation.

use crate::config::{Config, Sort, SortDirection, SortMode};
use crate::fs::listing::{Entry, EntryKind, ListingError, SymlinkKind};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Explain what the browser is doing with the current directory.
#[derive(Debug)]
pub enum Phase {
    /// The browser is waiting for one directory listing.
    Loading {
        /// Explain which path should receive focus after the listing loads.
        focus: FocusRequest,
    },
    /// The browser has one current directory listing.
    Ready {
        /// Keep every entry from the current directory.
        entries: Vec<Entry>,
    },
    /// The browser could not read the current directory.
    Failed {
        /// Explain why the directory read failed.
        error: ListingError,
    },
}

/// Explain which path should receive focus after a listing loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusRequest {
    /// Focus the first visible entry.
    None,
    /// Preserve the current focused path when it still exists.
    Preserve,
    /// Focus this exact path when it is visible.
    Path(PathBuf),
}

/// Keep the browser's focused entry and range anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    /// No entry currently has focus.
    None,
    /// One visible entry has focus.
    Entry {
        /// The focused path.
        path: PathBuf,
        /// The path used as the origin for range selection.
        anchor: Option<PathBuf>,
    },
}

/// Keep the browser preferences that come from config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    /// Show entries whose names begin with a dot.
    pub show_hidden: bool,
    /// Keep the browser sort mode and direction.
    pub sort: Sort,
}

impl Preferences {
    /// Read the browser preferences from one config snapshot.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        Self { show_hidden: config.browser().show_hidden(), sort: config.browser().sort() }
    }
}

/// Apply one browser event and return its effect.
#[derive(Debug)]
pub enum Event {
    /// Move to another directory and request its listing.
    Navigate {
        /// The directory to open.
        location: PathBuf,
        /// Focus this file after the listing loads when it is set.
        selected: Option<PathBuf>,
    },
    /// Accept one successful directory listing.
    ListingLoaded {
        /// The load generation that produced this listing.
        generation: u64,
        /// Every entry from the directory.
        entries: Vec<Entry>,
    },
    /// Accept one failed directory listing.
    ListingFailed {
        /// The load generation that produced this failure.
        generation: u64,
        /// Explain why the directory read failed.
        error: ListingError,
    },
    /// Move the focused entry.
    MoveFocus(FocusMove),
    /// Toggle the focused entry's selection.
    ToggleSelection,
    /// Select every visible entry.
    SelectAll,
    /// Clear every selected path.
    ClearSelection,
    /// Open the focused directory or file.
    OpenFocused,
    /// Open the parent directory.
    GoToParent,
    /// Read the current directory again.
    Refresh,
    /// Show or hide entries whose names begin with a dot.
    ToggleHiddenFiles,
    /// Choose a new sort mode and use its natural direction.
    SetSort(SortMode),
    /// Reverse the current sort direction.
    ReverseSort,
}

/// Explain how the focused entry should move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMove {
    /// Move to the previous visible entry.
    Previous,
    /// Move to the next visible entry.
    Next,
    /// Move to the first visible entry.
    First,
    /// Move to the last visible entry.
    Last,
    /// Move by a count calculated from the visible UI height.
    ByCount {
        /// The number of entries to move.
        count: usize,
        /// Move backward when this is true.
        backwards: bool,
    },
}

/// Explain what the caller should do after one browser transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Nothing needs to happen outside the browser.
    None,
    /// Read one directory listing.
    Load {
        /// The directory to read.
        location: PathBuf,
        /// The generation that the result must carry.
        generation: u64,
    },
    /// Apply one navigation event.
    Navigate {
        /// The directory to open.
        location: PathBuf,
        /// Focus this file after the listing loads when it is set.
        selected: Option<PathBuf>,
    },
    /// Open one file with the platform's file handler.
    OpenFile {
        /// The file to open.
        path: PathBuf,
    },
}

/// Keep all mutable browser state in one owner.
#[derive(Debug)]
pub struct Browser {
    location: PathBuf,
    phase: Phase,
    focus: Focus,
    selection: BTreeSet<PathBuf>,
    preferences: Preferences,
    generation: u64,
}

impl Browser {
    /// Start one browser and request its first directory listing.
    #[must_use]
    pub fn start(location: PathBuf, preferences: Preferences) -> (Self, Effect) {
        Self::start_with_selection(location, preferences, None)
    }

    /// Start one browser and focus a selected path after its first listing loads.
    #[must_use]
    pub fn start_with_selection(
        location: PathBuf,
        preferences: Preferences,
        selected: Option<PathBuf>,
    ) -> (Self, Effect) {
        let request = selected.map_or(FocusRequest::None, FocusRequest::Path);
        let mut browser = Self {
            location,
            phase: Phase::Loading { focus: request.clone() },
            focus: Focus::None,
            selection: BTreeSet::new(),
            preferences,
            generation: 0,
        };
        let effect = browser.begin_load(1, request);
        (browser, effect)
    }

    /// Apply one event and return the effect that the caller must handle.
    pub fn apply(&mut self, event: Event) -> Effect {
        match event {
            Event::Navigate { location, selected } => self.navigate(location, selected),
            Event::ListingLoaded { generation, entries } => self.listing_loaded(generation, entries),
            Event::ListingFailed { generation, error } => self.listing_failed(generation, error),
            Event::MoveFocus(movement) => {
                self.move_focus(movement);
                Effect::None
            }
            Event::ToggleSelection => {
                self.toggle_selection();
                Effect::None
            }
            Event::SelectAll => {
                self.select_all();
                Effect::None
            }
            Event::ClearSelection => {
                self.selection.clear();
                Effect::None
            }
            Event::OpenFocused => self.open_focused(),
            Event::GoToParent => self.go_to_parent(),
            Event::Refresh => self.refresh(),
            Event::ToggleHiddenFiles => {
                self.toggle_hidden_files();
                Effect::None
            }
            Event::SetSort(mode) => {
                self.set_sort(mode);
                Effect::None
            }
            Event::ReverseSort => {
                self.reverse_sort();
                Effect::None
            }
        }
    }

    /// Return the current browser phase.
    #[must_use]
    pub const fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Return the current directory.
    #[must_use]
    pub fn location(&self) -> &Path {
        &self.location
    }

    /// Return the current focus.
    #[must_use]
    pub const fn focus(&self) -> &Focus {
        &self.focus
    }

    /// Return the focused path when one entry has focus.
    #[must_use]
    pub fn focused_path(&self) -> Option<&Path> {
        match &self.focus {
            Focus::None => None,
            Focus::Entry { path, .. } => Some(path),
        }
    }

    /// Return every selected path.
    #[must_use]
    pub const fn selection(&self) -> &BTreeSet<PathBuf> {
        &self.selection
    }

    /// Return the current browser preferences.
    #[must_use]
    pub const fn preferences(&self) -> Preferences {
        self.preferences
    }

    /// Return the newest load generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Return every entry from the current listing when one exists.
    #[must_use]
    pub fn entries(&self) -> Option<&[Entry]> {
        match &self.phase {
            Phase::Ready { entries } => Some(entries),
            Phase::Loading { .. } | Phase::Failed { .. } => None,
        }
    }

    /// Return every entry that the current preferences allow the user to see.
    #[must_use]
    pub fn visible_entries(&self) -> Vec<&Entry> {
        self.entries().map_or_else(Vec::new, |entries| visible_entries(entries, self.preferences.show_hidden))
    }

    fn navigate(&mut self, location: PathBuf, selected: Option<PathBuf>) -> Effect {
        let Some(generation) = self.generation.checked_add(1) else {
            return Effect::None;
        };
        self.location = location;
        self.selection.clear();
        self.focus = Focus::None;
        let request = selected.map_or(FocusRequest::None, FocusRequest::Path);
        self.begin_load(generation, request)
    }

    fn listing_loaded(&mut self, generation: u64, mut entries: Vec<Entry>) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let request = match &self.phase {
            Phase::Loading { focus } => focus.clone(),
            Phase::Ready { .. } | Phase::Failed { .. } => return Effect::None,
        };

        sort_entries(&mut entries, self.preferences.sort);
        self.selection.retain(|selected| entries.iter().any(|entry| entry.path == *selected));
        let current_focus = self.focused_path().map(Path::to_path_buf);
        let focus = choose_focus(&request, current_focus.as_deref(), &entries, self.preferences.show_hidden);
        self.focus = focus;
        self.phase = Phase::Ready { entries };
        Effect::None
    }

    fn listing_failed(&mut self, generation: u64, error: ListingError) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        if !matches!(self.phase, Phase::Loading { .. }) {
            return Effect::None;
        }
        self.selection.clear();
        self.focus = Focus::None;
        self.phase = Phase::Failed { error };
        Effect::None
    }

    fn move_focus(&mut self, movement: FocusMove) {
        let Some(entries) = self.entries() else {
            return;
        };
        let paths = visible_paths(entries, self.preferences.show_hidden);
        if paths.is_empty() {
            self.focus = Focus::None;
            return;
        }

        let current_index = self.focused_path().and_then(|focused| paths.iter().position(|path| *path == focused));
        let target_index = movement_index(movement, current_index, paths.len());
        let Some(path) = paths.get(target_index) else {
            self.focus = Focus::None;
            return;
        };
        let path = path.to_path_buf();
        self.focus = Focus::Entry { anchor: Some(path.clone()), path };
    }

    fn toggle_selection(&mut self) {
        let Some(path) = self.focused_path().map(Path::to_path_buf) else {
            return;
        };
        if !self.selection.remove(&path) {
            self.selection.insert(path);
        }
    }

    fn select_all(&mut self) {
        self.selection.clear();
        if let Some(entries) = self.entries() {
            let paths = visible_paths(entries, self.preferences.show_hidden)
                .into_iter()
                .map(Path::to_path_buf)
                .collect::<Vec<_>>();
            self.selection.extend(paths);
        }
    }

    fn open_focused(&self) -> Effect {
        let Some(focused) = self.focused_path() else {
            return Effect::None;
        };
        let Some(entries) = self.entries() else {
            return Effect::None;
        };
        let Some(entry) = entries.iter().find(|entry| entry.path == focused) else {
            return Effect::None;
        };

        match entry.kind {
            EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => {
                Effect::Navigate { location: entry.path.clone(), selected: None }
            }
            EntryKind::File | EntryKind::Symlink(SymlinkKind::File) => Effect::OpenFile { path: entry.path.clone() },
            EntryKind::Symlink(SymlinkKind::Missing | SymlinkKind::Other) | EntryKind::Other => Effect::None,
        }
    }

    fn go_to_parent(&self) -> Effect {
        self.location
            .parent()
            .map_or(Effect::None, |location| Effect::Navigate { location: location.to_path_buf(), selected: None })
    }

    fn refresh(&mut self) -> Effect {
        let Some(generation) = self.generation.checked_add(1) else {
            return Effect::None;
        };
        self.begin_load(generation, FocusRequest::Preserve)
    }

    fn toggle_hidden_files(&mut self) {
        self.preferences.show_hidden = !self.preferences.show_hidden;
        self.repair_focus();
    }

    fn set_sort(&mut self, mode: SortMode) {
        self.preferences.sort = Sort::new(mode, mode.natural_direction());
        self.sort_and_repair_focus();
    }

    fn reverse_sort(&mut self) {
        let direction = match self.preferences.sort.direction {
            SortDirection::Ascending => SortDirection::Descending,
            SortDirection::Descending => SortDirection::Ascending,
        };
        self.preferences.sort = Sort::new(self.preferences.sort.mode, direction);
        self.sort_and_repair_focus();
    }

    fn sort_and_repair_focus(&mut self) {
        if let Phase::Ready { entries } = &mut self.phase {
            sort_entries(entries, self.preferences.sort);
        }
        self.repair_focus();
    }

    fn repair_focus(&mut self) {
        let Some(entries) = self.entries() else {
            return;
        };
        let paths = visible_paths(entries, self.preferences.show_hidden);
        let focused = self.focused_path();
        if focused.is_some_and(|focused| paths.contains(&focused)) {
            return;
        }

        self.focus = paths.first().map_or(Focus::None, |path| {
            let path = path.to_path_buf();
            Focus::Entry { anchor: Some(path.clone()), path }
        });
    }

    fn begin_load(&mut self, generation: u64, focus: FocusRequest) -> Effect {
        self.generation = generation;
        self.phase = Phase::Loading { focus };
        Effect::Load { location: self.location.clone(), generation }
    }
}

fn choose_focus(request: &FocusRequest, current: Option<&Path>, entries: &[Entry], show_hidden: bool) -> Focus {
    let paths = visible_paths(entries, show_hidden);
    let requested = match request {
        FocusRequest::None => None,
        FocusRequest::Preserve => current,
        FocusRequest::Path(path) => Some(path.as_path()),
    };
    let selected =
        requested.and_then(|requested| paths.iter().find(|path| **path == requested)).or_else(|| paths.first());
    selected.map_or(Focus::None, |path| {
        let path = path.to_path_buf();
        Focus::Entry { anchor: Some(path.clone()), path }
    })
}

fn visible_entries(entries: &[Entry], show_hidden: bool) -> Vec<&Entry> {
    entries.iter().filter(|entry| show_hidden || !is_hidden(&entry.name)).collect()
}

fn visible_paths(entries: &[Entry], show_hidden: bool) -> Vec<&Path> {
    visible_entries(entries, show_hidden).into_iter().map(|entry| entry.path.as_path()).collect()
}

fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

fn movement_index(movement: FocusMove, current: Option<usize>, length: usize) -> usize {
    match movement {
        FocusMove::First => 0,
        FocusMove::Last => length - 1,
        FocusMove::Previous => current.map_or(length - 1, |index| index.saturating_sub(1)),
        FocusMove::Next => current.map_or(0, |index| index.saturating_add(1).min(length - 1)),
        FocusMove::ByCount { count, backwards } => match (current, backwards) {
            (None, false) => 0,
            (None, true) => length.saturating_sub(1 + count),
            (Some(index), false) => index.saturating_add(count).min(length - 1),
            (Some(index), true) => index.saturating_sub(count),
        },
    }
}

fn sort_entries(entries: &mut [Entry], sort: Sort) {
    entries.sort_by(|left, right| compare_entries(left, right, sort));
}

fn compare_entries(left: &Entry, right: &Entry, sort: Sort) -> Ordering {
    let directory_order = directory_rank(&left.kind).cmp(&directory_rank(&right.kind));
    if directory_order != Ordering::Equal {
        return directory_order;
    }

    let primary = match sort.mode {
        SortMode::Name => apply_direction(compare_names(&left.name, &right.name), sort.direction),
        SortMode::Size => compare_optional(left.size.as_ref(), right.size.as_ref(), sort.direction),
        SortMode::Modified => compare_optional(left.modified.as_ref(), right.modified.as_ref(), sort.direction),
        SortMode::Type => apply_direction(compare_extensions(&left.path, &right.path), sort.direction),
    };
    if primary != Ordering::Equal {
        return primary;
    }
    compare_names(&left.name, &right.name)
}

fn directory_rank(kind: &EntryKind) -> u8 {
    match kind {
        EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => 0,
        EntryKind::File
        | EntryKind::Symlink(SymlinkKind::File | SymlinkKind::Missing | SymlinkKind::Other)
        | EntryKind::Other => 1,
    }
}

fn compare_names(left: &OsStr, right: &OsStr) -> Ordering {
    left.as_encoded_bytes().cmp(right.as_encoded_bytes())
}

fn compare_optional<T: Ord>(left: Option<&T>, right: Option<&T>, direction: SortDirection) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => apply_direction(left.cmp(right), direction),
    }
}

fn compare_extensions(left: &Path, right: &Path) -> Ordering {
    let left = left.extension().map_or(&[][..], OsStr::as_encoded_bytes);
    let right = right.extension().map_or(&[][..], OsStr::as_encoded_bytes);
    for (left, right) in left.iter().zip(right) {
        let ordering = left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase());
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

fn apply_direction(ordering: Ordering, direction: SortDirection) -> Ordering {
    match direction {
        SortDirection::Ascending => ordering,
        SortDirection::Descending => ordering.reverse(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Browser, Effect, Event, Focus, FocusMove, Phase, Preferences, Sort};
    use crate::config::{BrowserConfig, Config, SortDirection, SortMode};
    use crate::fs::listing::{Entry, EntryKind, ListingError};
    use std::ffi::OsString;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, UNIX_EPOCH};

    fn preferences() -> Preferences {
        Preferences { show_hidden: false, sort: Sort::new(SortMode::Name, SortDirection::Ascending) }
    }

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry { path: PathBuf::from("/tmp").join(name), name: OsString::from(name), kind, size: None, modified: None }
    }

    fn file(name: &str, size: Option<u64>) -> Entry {
        Entry { size, ..entry(name, EntryKind::File) }
    }

    fn ready(entries: Vec<Entry>) -> Browser {
        let (mut browser, effect) = Browser::start(PathBuf::from("/tmp"), preferences());
        assert!(matches!(effect, Effect::Load { generation: 1, .. }));
        let effect = browser.apply(Event::ListingLoaded { generation: 1, entries });
        assert_eq!(effect, Effect::None);
        browser
    }

    #[test]
    fn starts_with_config_backed_preferences() {
        let config = Config::new(BrowserConfig::new(true, Sort::new(SortMode::Size, SortDirection::Descending)));
        let preferences = Preferences::from_config(&config);

        let (mut browser, _) = Browser::start(PathBuf::from("/tmp"), preferences);

        assert!(browser.preferences().show_hidden);
        assert_eq!(browser.preferences().sort.mode, SortMode::Size);
        assert_eq!(browser.preferences().sort.direction, SortDirection::Descending);

        browser.apply(Event::ListingLoaded {
            generation: 1,
            entries: vec![file("alpha", Some(1)), file("beta", Some(2))],
        });

        assert_eq!(browser.visible_entries()[0].name, OsString::from("beta"));
    }

    #[test]
    fn starts_in_loading_and_requests_the_first_directory() {
        let (browser, effect) = Browser::start(PathBuf::from("/tmp"), preferences());

        assert!(matches!(browser.phase(), Phase::Loading { .. }));
        assert_eq!(effect, Effect::Load { location: PathBuf::from("/tmp"), generation: 1 });
        assert_eq!(browser.generation(), 1);
    }

    #[test]
    fn ignores_a_stale_successful_listing() {
        let (mut browser, _) = Browser::start(PathBuf::from("/tmp"), preferences());
        let effect = browser.apply(Event::ListingLoaded { generation: 0, entries: vec![file("file", None)] });

        assert_eq!(effect, Effect::None);
        assert!(matches!(browser.phase(), Phase::Loading { .. }));
        assert_eq!(browser.focus(), &Focus::None);
    }

    #[test]
    fn ignores_a_stale_failed_listing() {
        let (mut browser, _) = Browser::start(PathBuf::from("/tmp"), preferences());
        let effect = browser.apply(Event::ListingFailed {
            generation: 0,
            error: ListingError::Open { path: PathBuf::from("/tmp"), source: io::Error::other("old failure") },
        });

        assert_eq!(effect, Effect::None);
        assert!(matches!(browser.phase(), Phase::Loading { .. }));
    }

    #[test]
    fn enters_ready_and_focuses_the_first_visible_entry() {
        let browser = ready(vec![file("alpha", None), file("beta", None)]);

        assert!(matches!(browser.phase(), Phase::Ready { .. }));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/alpha")));
        assert_eq!(browser.visible_entries().len(), 2);
    }

    #[test]
    fn enters_failed_after_the_current_listing_fails() {
        let (mut browser, _) = Browser::start(PathBuf::from("/tmp"), preferences());
        let error = ListingError::Open { path: PathBuf::from("/tmp"), source: io::Error::other("read failure") };
        let effect = browser.apply(Event::ListingFailed { generation: 1, error });

        assert_eq!(effect, Effect::None);
        assert!(matches!(browser.phase(), Phase::Failed { .. }));
    }

    #[test]
    fn navigation_clears_selection_and_requests_a_new_listing() {
        let mut browser = ready(vec![file("alpha", None)]);
        browser.apply(Event::ToggleSelection);
        let effect = browser.apply(Event::Navigate { location: PathBuf::from("/other"), selected: None });

        assert_eq!(effect, Effect::Load { location: PathBuf::from("/other"), generation: 2 });
        assert_eq!(browser.location(), Path::new("/other"));
        assert!(browser.selection().is_empty());
        assert_eq!(browser.focus(), &Focus::None);
    }

    #[test]
    fn restores_an_explicitly_requested_file() {
        let (mut browser, effect) =
            Browser::start_with_selection(PathBuf::from("/tmp"), preferences(), Some(PathBuf::from("/tmp/beta")));
        assert_eq!(effect, Effect::Load { location: PathBuf::from("/tmp"), generation: 1 });
        browser.apply(Event::ListingLoaded { generation: 1, entries: vec![file("alpha", None), file("beta", None)] });

        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/beta")));
    }

    #[test]
    fn refresh_keeps_focus_and_selection_for_paths_that_still_exist() {
        let mut browser = ready(vec![file("alpha", None), file("beta", None)]);
        browser.apply(Event::MoveFocus(FocusMove::Next));
        browser.apply(Event::ToggleSelection);
        let effect = browser.apply(Event::Refresh);

        assert_eq!(effect, Effect::Load { location: PathBuf::from("/tmp"), generation: 2 });
        browser.apply(Event::ListingLoaded { generation: 2, entries: vec![file("alpha", None), file("beta", None)] });

        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/beta")));
        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(Path::new("/tmp/beta")));
    }

    #[test]
    fn refresh_removes_focus_and_selection_for_missing_paths() {
        let mut browser = ready(vec![file("alpha", None), file("beta", None)]);
        browser.apply(Event::MoveFocus(FocusMove::Next));
        browser.apply(Event::ToggleSelection);
        browser.apply(Event::Refresh);
        browser.apply(Event::ListingLoaded { generation: 2, entries: vec![file("alpha", None)] });

        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/alpha")));
        assert!(browser.selection().is_empty());
    }

    #[test]
    fn moves_focus_without_leaving_the_visible_list() {
        let mut browser = ready(vec![file("alpha", None), file("beta", None), file("gamma", None)]);

        browser.apply(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/beta")));
        browser.apply(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/gamma")));
        browser.apply(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/gamma")));
        browser.apply(Event::MoveFocus(FocusMove::Previous));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/beta")));
    }

    #[test]
    fn moves_focus_to_the_first_last_and_counted_positions() {
        let mut browser =
            ready(vec![file("alpha", None), file("beta", None), file("gamma", None), file("delta", None)]);

        browser.apply(Event::MoveFocus(FocusMove::Last));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/gamma")));
        browser.apply(Event::MoveFocus(FocusMove::First));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/alpha")));
        browser.apply(Event::MoveFocus(FocusMove::ByCount { count: 2, backwards: false }));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/delta")));
        browser.apply(Event::MoveFocus(FocusMove::ByCount { count: 2, backwards: true }));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/alpha")));
    }

    #[test]
    fn toggles_selects_and_clears_visible_entries() {
        let mut browser = ready(vec![file("alpha", None), file("beta", None)]);

        browser.apply(Event::ToggleSelection);
        assert_eq!(browser.selection().len(), 1);
        browser.apply(Event::ToggleSelection);
        assert!(browser.selection().is_empty());
        browser.apply(Event::SelectAll);
        assert_eq!(browser.selection().len(), 2);
        browser.apply(Event::ClearSelection);
        assert!(browser.selection().is_empty());
    }

    #[test]
    fn opens_directories_and_files_through_effects() {
        let mut browser = ready(vec![entry("directory", EntryKind::Directory), file("file", None)]);

        browser.apply(Event::MoveFocus(FocusMove::First));
        assert_eq!(
            browser.apply(Event::OpenFocused),
            Effect::Navigate { location: PathBuf::from("/tmp/directory"), selected: None }
        );
        browser.apply(Event::MoveFocus(FocusMove::Next));
        assert_eq!(browser.apply(Event::OpenFocused), Effect::OpenFile { path: PathBuf::from("/tmp/file") });
    }

    #[test]
    fn navigates_to_the_parent_directory() {
        let mut browser = ready(vec![file("alpha", None)]);

        assert_eq!(browser.apply(Event::GoToParent), Effect::Navigate { location: PathBuf::from("/"), selected: None });
    }

    #[test]
    fn hides_and_reveals_dotfiles_without_another_listing() {
        let mut browser = ready(vec![file("alpha", None), file(".hidden", None)]);

        assert_eq!(browser.visible_entries().len(), 1);
        browser.apply(Event::ToggleHiddenFiles);
        assert_eq!(browser.visible_entries().len(), 2);
        assert_eq!(browser.generation(), 1);
        browser.apply(Event::ToggleHiddenFiles);
        assert_eq!(browser.visible_entries().len(), 1);
    }

    #[test]
    fn moves_focus_when_its_entry_becomes_hidden() {
        let preferences = Preferences { show_hidden: true, ..preferences() };
        let (mut browser, _) = Browser::start(PathBuf::from("/tmp"), preferences);
        browser
            .apply(Event::ListingLoaded { generation: 1, entries: vec![file(".hidden", None), file("alpha", None)] });
        browser.apply(Event::MoveFocus(FocusMove::First));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/.hidden")));

        browser.apply(Event::ToggleHiddenFiles);

        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/alpha")));
    }

    #[test]
    fn keeps_focus_by_path_after_sorting_and_reversing() {
        let mut browser = ready(vec![file("alpha", Some(1)), file("beta", Some(2))]);
        browser.apply(Event::MoveFocus(FocusMove::Next));

        browser.apply(Event::SetSort(SortMode::Size));
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/beta")));
        browser.apply(Event::ReverseSort);
        assert_eq!(browser.focused_path(), Some(Path::new("/tmp/beta")));
    }

    #[test]
    fn reverses_name_order() {
        let mut browser = ready(vec![file("alpha", None), file("beta", None)]);

        browser.apply(Event::ReverseSort);

        assert_eq!(browser.visible_entries()[0].name, OsString::from("beta"));
        assert_eq!(browser.visible_entries()[1].name, OsString::from("alpha"));
    }

    #[test]
    fn keeps_directories_before_files_in_both_directions() {
        let mut browser = ready(vec![file("alpha", None), entry("directory", EntryKind::Directory)]);

        browser.apply(Event::SetSort(SortMode::Name));
        assert_eq!(browser.visible_entries()[0].name, OsString::from("directory"));
        browser.apply(Event::ReverseSort);
        assert_eq!(browser.visible_entries()[0].name, OsString::from("directory"));
    }

    #[test]
    fn keeps_missing_metadata_after_known_metadata() {
        let mut browser = ready(vec![file("missing", None), file("known", Some(10))]);

        browser.apply(Event::SetSort(SortMode::Size));

        assert_eq!(browser.visible_entries()[0].name, OsString::from("known"));
        assert_eq!(browser.visible_entries()[1].name, OsString::from("missing"));
    }

    #[test]
    fn sorts_by_modification_time_with_missing_values_last() {
        let mut browser = ready(vec![
            file("old", None),
            Entry { modified: Some(UNIX_EPOCH + Duration::from_secs(10)), ..file("new", None) },
        ]);

        browser.apply(Event::SetSort(SortMode::Modified));

        assert_eq!(browser.visible_entries()[0].name, OsString::from("new"));
        assert_eq!(browser.visible_entries()[1].name, OsString::from("old"));
    }

    #[test]
    fn sorts_by_extension_and_name() {
        let mut browser = ready(vec![file("zeta.txt", None), file("alpha.txt", None), file("binary.bin", None)]);

        browser.apply(Event::SetSort(SortMode::Type));

        assert_eq!(browser.visible_entries()[0].name, OsString::from("binary.bin"));
        assert_eq!(browser.visible_entries()[1].name, OsString::from("alpha.txt"));
        assert_eq!(browser.visible_entries()[2].name, OsString::from("zeta.txt"));
    }
}
