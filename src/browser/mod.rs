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
//! events open, replace, close, schedule, load, and activate the query. Listing
//! events complete a load with a matching generation, reveal the placeholder,
//! and patch window stats by path.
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
//! - An unfocused navigation leaves no focus highlight, since its own cursor
//!   keeps the keyboard elsewhere.
//! - Hidden-file, sort, and refresh changes keep focus and selection by path.
//! - One owner applies every transition.
//! - Search never mutates the listing phase; recursive hits live in the search.
//! - A search result from an older search generation changes nothing.
//! - Opening, replacing, and settling a search keep the focused path visible,
//!   or select the first match, or leave no focus.
//! - A new query and a close both bump the search generation and cancel work.
//! - An empty query shows the full listing but stays open.
//! - Ranking is directories first, then the match rank, then the active sort.
//! - Highlight ranges are exactly the ranges the matcher used.

pub mod geometry;
pub mod history;

use crate::browser::geometry::display_name;
use crate::fs::listing::{Entry, EntryKind, ListingError, SymlinkKind};
use crate::fs::location::Location;
use crate::fs::search::{SearchError, SearchHit, SearchOutcome, match_name};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The file presentation shown in the browser area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord, Hash)]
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
        /// How the file area paints while the read is in flight.
        stage: LoadingStage,
    },
    /// The listing is ready to display.
    Ready {
        /// The sorted entries, hidden ones included. Shared so a filter rank
        /// can take the snapshot without copying it.
        entries: std::sync::Arc<[Entry]>,
    },
    /// The directory read failed.
    Failed {
        /// The listing error.
        error: ListingError,
    },
}

/// What the file area shows during a load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadingStage {
    /// The previous tiles stay on screen until the delay expires.
    Quiet,
    /// The centered animated placeholder replaces the tiles.
    Placeholder,
}

/// Which entry to focus after a load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusRequest {
    /// Focus the first visible entry.
    None,
    /// Focus nothing, leaving the listing without a focus highlight.
    Skip,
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

/// The search state. One owner holds the query and everything derived from it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Search {
    /// No search box is open.
    #[default]
    Closed,
    /// The search box is open with one query.
    Open {
        /// The current query.
        query: String,
        /// Where the query applies.
        scope: SearchScope,
    },
}

/// Where an open query applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchScope {
    /// Filter and rank the open folder only.
    Filter(FilterPhase),
    /// Walk the subtree for this query.
    Recursive(SearchPhase),
}

/// The debounce phase of a filtered rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterPhase {
    /// The debounce has not fired yet; the previous results stay visible.
    Pending,
    /// A worker is ranking the listing; the previous results stay visible.
    Ranking {
        /// The listing generation the job ranked.
        listing_generation: u64,
    },
    /// The filtered cache matches the query.
    Ready,
}

/// The async phase of a recursive search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchPhase {
    /// The debounce has not fired yet.
    Pending,
    /// A worker is walking the subtree.
    Walking,
    /// The best ranked hits, capped by the search walker.
    Ready {
        /// The ranked hits.
        hits: Vec<SearchHit>,
    },
    /// The walk could not run.
    Failed {
        /// The walk error.
        error: SearchError,
    },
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
    /// Move to another location and leave no entry focused.
    ///
    /// The sidebar navigates this way: its own cursor keeps the keyboard, so a
    /// file-area focus highlight would point at a file the user never chose.
    NavigateUnfocused {
        /// The new location.
        location: Location,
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
    /// The loading delay expired, so the placeholder may paint.
    LoadingPlaceholderShown {
        /// The generation the delay was stamped with.
        generation: u64,
    },
    /// Metadata for one visible or selected window settled.
    StatsLoaded {
        /// The generation of the listing the stats belong to.
        generation: u64,
        /// One patch per stat'ed path.
        updates: Vec<crate::fs::listing::StatUpdate>,
        /// Whether the pass covered every entry and the listing must re-sort.
        resort: bool,
    },
    /// Move the focused entry and select it.
    MoveFocus(FocusMove),
    /// Replace the selection with these paths and focus the first.
    SetSelection(Vec<PathBuf>),
    /// Focus the first visible entry without changing the selection.
    FocusFirst,
    /// Move the focused entry and extend the selection from the anchor.
    ExtendFocus(FocusMove),
    /// Focus one entry and select only it.
    Click {
        /// The clicked entry.
        path: PathBuf,
    },
    /// Right click one entry: keep a selection that already contains it,
    /// otherwise replace the selection. Focus and anchor it; never navigate.
    ContextClick {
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
    /// Flip every visible entry's selection membership.
    InvertSelection,
    /// Clear the selection and keep the focus highlight.
    ClearSelection,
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
    /// Open the search box from the file area.
    OpenSearch {
        /// The seed query.
        query: String,
        /// Whether the shell allows a subtree walk.
        recursive: bool,
    },
    /// Replace the open query.
    ReplaceSearch {
        /// The new query.
        query: String,
        /// Whether the shell allows a subtree walk.
        recursive: bool,
    },
    /// The debounce fired for one search generation.
    SearchDue {
        /// The stamped generation.
        generation: u64,
    },
    /// A filtered rank settled.
    FilterRanked {
        /// The stamped search generation.
        generation: u64,
        /// The listing generation the job ranked.
        listing_generation: u64,
        /// The matching paths, in rank order.
        paths: Vec<PathBuf>,
    },
    /// A recursive walk settled.
    SearchLoaded {
        /// The stamped generation.
        generation: u64,
        /// The walk outcome.
        outcome: SearchOutcome,
    },
    /// Close the search box and restore focus over the listing.
    CloseSearch,
    /// Open the best ranked hit, or close when there is none.
    ActivateSearch,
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
    /// A load failed but the previous listing was restored.
    Error(String),
    /// A load failed and the restored listing still needs this search effect.
    ErrorThen {
        /// The failure message.
        message: String,
        /// The search re-arm that follows the restore.
        then: Box<Effect>,
    },
    /// Schedule the debounced walk for one search generation.
    ScheduleSearch {
        /// The stamped generation.
        generation: u64,
    },
    /// Rank the ready listing for one filtered search generation.
    RankFilter {
        /// The stamped search generation.
        generation: u64,
        /// The listing generation the job ranks.
        listing_generation: u64,
        /// The shared ready listing, so the event thread does not copy it.
        entries: std::sync::Arc<[Entry]>,
    },
    /// Start the walk for one search generation.
    Walk {
        /// The directory root.
        root: PathBuf,
        /// The query.
        query: String,
        /// The stamped generation.
        generation: u64,
        /// Whether dotfiles are searched.
        show_hidden: bool,
    },
}

/// The current visible projection, derived from the phase and search.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum VisibleSet {
    /// The hidden-filtered phase listing, in sort order.
    #[default]
    All,
    /// Matching phase entries, as indices into the ready listing.
    Filtered(Vec<usize>),
    /// The recursive hits.
    Hits,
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
    search: Search,
    search_generation: u64,
    visible: VisibleSet,
    /// The last good location and projection kept for a failed load.
    rollback: Option<Rollback>,
    /// A selection that arrived before its refreshed listing was ready.
    pending_selection: Option<Vec<PathBuf>>,
}

/// The last good state a failed refresh or navigation restores.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rollback {
    location: Location,
    phase: Phase,
    focus: Focus,
    selection: BTreeSet<PathBuf>,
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
                let focus = selected.as_ref().map_or(FocusRequest::None, |path| FocusRequest::Path(path.clone()));
                self.navigate(location, focus)
            }
            Event::NavigateUnfocused { location } => self.navigate(location, FocusRequest::Skip),
            Event::ListingLoaded { generation, entries } => self.listing_loaded(generation, entries),
            Event::ListingFailed { generation, error } => self.listing_failed(generation, error),
            Event::LoadingPlaceholderShown { generation } => self.loading_placeholder_shown(generation),
            Event::StatsLoaded { generation, updates, resort } => self.stats_loaded(generation, &updates, resort),
            Event::MoveFocus(move_) => self.move_focus(move_, false),
            Event::FocusFirst => {
                self.restore_focus(FocusRequest::None);
                Effect::None
            }
            Event::SetSelection(paths) => self.set_selection(paths),
            Event::ExtendFocus(move_) => self.move_focus(move_, true),
            Event::Click { path } => self.click(path),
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
            Event::ResetPreferences(preferences) => self.reset_preferences(preferences),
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

    /// The shared ready listing, when one is loaded.
    #[must_use]
    pub fn ready_snapshot(&self) -> Option<std::sync::Arc<[Entry]>> {
        match &self.phase {
            Phase::Ready { entries } => Some(std::sync::Arc::clone(entries)),
            Phase::Loading { .. } | Phase::Failed { .. } => None,
        }
    }

    /// The entries that are currently visible, in display order.
    #[must_use]
    pub fn visible_entries(&self) -> Vec<&Entry> {
        let Phase::Ready { entries } = &self.phase else {
            return Vec::new();
        };
        match &self.visible {
            VisibleSet::All => {
                entries.iter().filter(|entry| self.preferences.show_hidden || !is_hidden(entry)).collect()
            }
            VisibleSet::Filtered(indices) => indices.iter().filter_map(|index| entries.get(*index)).collect(),
            VisibleSet::Hits => match &self.search {
                Search::Open { scope: SearchScope::Recursive(SearchPhase::Ready { hits }), .. } => {
                    hits.iter().map(|hit| &hit.entry).collect()
                }
                Search::Closed | Search::Open { .. } => Vec::new(),
            },
        }
    }

    /// The hidden entry count in the ready listing, regardless of the filter.
    ///
    /// The status bar uses this beside `visible_entries`; showing dotfiles
    /// does not change the count.
    #[must_use]
    pub fn hidden_entry_count(&self) -> usize {
        let Phase::Ready { entries } = &self.phase else {
            return 0;
        };
        entries.iter().filter(|entry| is_hidden(entry)).count()
    }

    /// Rebuild the visible projection after a phase, query, or preference
    /// change. One owner keeps the cheap `visible_entries` read a projection.
    fn rebuild_visible(&mut self) {
        let phase_entries = match &self.phase {
            Phase::Ready { entries } => entries,
            Phase::Loading { .. } | Phase::Failed { .. } => {
                self.visible = VisibleSet::All;
                return;
            }
        };
        let visible = match &self.search {
            Search::Closed => VisibleSet::All,
            Search::Open { query, .. } if query.is_empty() => VisibleSet::All,
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Ready { .. }), .. } => VisibleSet::Hits,
            Search::Open { scope: SearchScope::Recursive(_), .. } => {
                // A pending or walking rebuild keeps the previous hits visible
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

    /// Freeze the previous recursive hits into explicit indices while the
    /// scope leaves `Ready`. A pending or walking rebuild keeps them visible
    /// instead of resolving `Hits` against a phase that no longer has any.
    fn freeze_hits(&mut self) {
        let Search::Open { scope: SearchScope::Recursive(SearchPhase::Ready { hits }), .. } = &self.search else {
            return;
        };
        let entries = self.ready_entries();
        if entries.is_empty() {
            return;
        }
        let index: std::collections::HashMap<&Path, usize> =
            entries.iter().enumerate().map(|(index, entry)| (entry.path.as_path(), index)).collect();
        let indices: Vec<usize> = hits.iter().filter_map(|hit| index.get(hit.entry.path.as_path()).copied()).collect();
        self.visible = VisibleSet::Filtered(indices);
    }

    fn navigate(&mut self, location: Location, focus: FocusRequest) -> Effect {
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

    /// Keep the first ready state across a burst of overlapping navigation.
    /// A second navigation while a load runs must not snapshot its unserved
    /// `Loading` phase over the last good listing.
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
        }
    }

    fn listing_loaded(&mut self, generation: u64, mut entries: Vec<Entry>) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let request = match &self.phase {
            Phase::Loading { focus, .. } => focus.clone(),
            Phase::Ready { .. } | Phase::Failed { .. } => FocusRequest::Preserve,
        };
        sort_entries(&mut entries, self.preferences);
        self.phase = Phase::Ready { entries: std::sync::Arc::from(entries) };
        self.rollback = None;
        self.rebuild_visible();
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

    fn listing_failed(&mut self, generation: u64, error: ListingError) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let message = format!("{} failed: {error}", self.location.label());
        self.pending_selection = None;
        if let Some(rollback) = self.rollback.take() {
            self.location = rollback.location;
            self.phase = rollback.phase;
            self.focus = rollback.focus;
            self.selection = rollback.selection;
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
        self.visible = VisibleSet::All;
        self.focus = Focus::None;
        self.selection.clear();
        Effect::Error(message)
    }

    fn loading_placeholder_shown(&mut self, generation: u64) -> Effect {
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
    fn stats_loaded(&mut self, generation: u64, updates: &[crate::fs::listing::StatUpdate], resort: bool) -> Effect {
        if generation != self.generation {
            return Effect::None;
        }
        let Phase::Ready { entries } = &mut self.phase else {
            return Effect::None;
        };
        let entries = std::sync::Arc::make_mut(entries);
        let index: std::collections::HashMap<PathBuf, usize> =
            entries.iter().enumerate().map(|(index, entry)| (entry.path.clone(), index)).collect();
        for update in updates {
            let Some(at) = index.get(&update.path).copied() else { continue };
            let Some(entry) = entries.get_mut(at) else { continue };
            entry.access = update.access;
            entry.size = update.size;
            entry.modified = update.modified;
        }
        if resort {
            self.resort();
            self.sort_search_hits();
            self.rebuild_visible();
            return self.rearm_filter();
        }
        Effect::None
    }

    /// Every entry in the ready listing, hidden ones included.
    #[must_use]
    pub fn ready_entries(&self) -> &[Entry] {
        match &self.phase {
            Phase::Ready { entries } => entries,
            Phase::Loading { .. } | Phase::Failed { .. } => &[],
        }
    }

    fn refresh(&mut self) -> Effect {
        self.capture_rollback();
        self.generation = self.generation.saturating_add(1);
        self.schedule_search_if_recursive();
        if let Search::Open { query, scope: SearchScope::Filter(phase) } = &mut self.search
            && !query.is_empty()
        {
            *phase = FilterPhase::Pending;
        }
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

    fn context_click(&mut self, path: PathBuf) -> Effect {
        self.focus = Focus::Entry { path: path.clone(), anchor: Some(path.clone()) };
        if !self.selection.contains(&path) {
            self.selection.clear();
            self.selection.insert(path);
        }
        Effect::None
    }

    fn set_selection(&mut self, paths: Vec<PathBuf>) -> Effect {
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

    /// Replace the selection with the paths still in the ready listing and
    /// focus the first one.
    fn apply_selection(&mut self, paths: Vec<PathBuf>) {
        let Phase::Ready { entries } = &self.phase else {
            self.selection.clear();
            self.focus = Focus::None;
            return;
        };
        self.selection.clear();
        let mut focused = None;
        for path in paths {
            if entries.iter().any(|entry| entry.path == path) {
                if focused.is_none() {
                    focused = Some(path.clone());
                }
                self.selection.insert(path);
            }
        }
        self.focus = focused.map_or(Focus::None, |path| Focus::Entry { path: path.clone(), anchor: Some(path) });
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

    fn invert_selection(&mut self) -> Effect {
        for path in self.visible_paths() {
            toggle_set(&mut self.selection, path);
        }
        Effect::None
    }

    fn clear_selection(&mut self) -> Effect {
        self.selection.clear();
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

    fn reset_preferences(&mut self, preferences: Preferences) -> Effect {
        self.preferences = preferences;
        self.resort();
        self.rebuild_visible();
        self.repair_search_focus(true);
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
        self.preferences.zoom = (self.preferences.zoom + delta).clamp(-2, 4);
        Effect::None
    }

    fn resort(&mut self) {
        if let Phase::Ready { entries } = &mut self.phase {
            sort_entries(std::sync::Arc::make_mut(entries), self.preferences);
        }
    }

    fn bump_search_generation(&mut self) -> u64 {
        self.search_generation = self.search_generation.saturating_add(1);
        self.search_generation
    }

    /// The scope one query may use: a subtree walk only in a real directory.
    fn search_scope(&self, recursive: bool) -> SearchScope {
        if recursive && matches!(self.location, Location::Directory(_)) {
            SearchScope::Recursive(SearchPhase::Pending)
        } else {
            SearchScope::Filter(FilterPhase::Ready)
        }
    }

    fn open_search(&mut self, query: String, recursive: bool) -> Effect {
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

    fn replace_search(&mut self, query: String, recursive: bool) -> Effect {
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
            self.repair_search_focus(true);
            return Effect::ScheduleSearch { generation };
        }
        self.search = Search::Open { query, scope: SearchScope::Filter(FilterPhase::Ready) };
        self.bump_search_generation();
        self.rebuild_visible();
        self.repair_search_focus(true);
        Effect::None
    }

    fn search_due(&mut self, generation: u64) -> Effect {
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
        *phase = SearchPhase::Walking;
        let effect = Effect::Walk {
            root: root.clone(),
            query: query.clone(),
            generation,
            show_hidden: self.preferences.show_hidden,
        };
        self.rebuild_visible();
        effect
    }

    fn filter_ranked(&mut self, generation: u64, listing_generation: u64, paths: &[PathBuf]) -> Effect {
        if generation != self.search_generation || listing_generation != self.generation {
            return Effect::None;
        }
        let Search::Open { scope, .. } = &mut self.search else {
            return Effect::None;
        };
        if !matches!(scope, SearchScope::Filter(FilterPhase::Ranking { .. })) {
            return Effect::None;
        }
        let Phase::Ready { entries } = &self.phase else {
            return Effect::None;
        };
        // The worker already ranked the paths. Map each to its current index
        // once and keep that order; sorting by index would replace rank with
        // listing order.
        let index_by_path: std::collections::HashMap<&Path, usize> =
            entries.iter().enumerate().map(|(index, entry)| (entry.path.as_path(), index)).collect();
        let indices: Vec<usize> = paths.iter().filter_map(|path| index_by_path.get(path.as_path()).copied()).collect();
        *scope = SearchScope::Filter(FilterPhase::Ready);
        self.visible = VisibleSet::Filtered(indices);
        self.repair_search_focus(true);
        self.prune_selection();
        Effect::None
    }

    fn search_loaded(&mut self, generation: u64, outcome: SearchOutcome) -> Effect {
        if generation != self.search_generation {
            return Effect::None;
        }
        let Search::Open { scope: SearchScope::Recursive(_), .. } = &self.search else {
            return Effect::None;
        };
        let phase = match outcome {
            SearchOutcome::Found(mut hits) => {
                hits.sort_by(|left, right| compare_search_hits(left, right, self.preferences));
                hits.truncate(crate::fs::search::SEARCH_RESULT_LIMIT);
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

    fn close_search(&mut self) -> Effect {
        self.close_search_scope();
        self.restore_focus(FocusRequest::Preserve);
        self.prune_selection();
        Effect::None
    }

    fn close_search_scope(&mut self) {
        if matches!(self.search, Search::Open { .. }) {
            self.search = Search::Closed;
        }
        self.rebuild_visible();
        self.bump_search_generation();
    }

    fn activate_search(&mut self) -> Effect {
        if !self.searching() {
            return Effect::None;
        }
        let pending_rank = matches!(
            self.search,
            Search::Open { scope: SearchScope::Filter(FilterPhase::Pending | FilterPhase::Ranking { .. }), .. }
        );
        let chosen = if pending_rank {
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
            let chosen = self
                .visible_entries()
                .into_iter()
                .find(|entry| matches!(entry.kind, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory)));
            chosen.or_else(|| self.visible_entries().into_iter().next()).map(|entry| (entry.path.clone(), entry.kind))
        };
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
                self.restore_focus(FocusRequest::None);
                Effect::None
            }
        }
    }

    /// Keep the focused path visible, otherwise select the first match, or
    /// leave no focus when the listing is empty.
    fn repair_search_focus(&mut self, select_first: bool) {
        let paths = self.visible_paths();
        if let Some(path) = self.focused_path().filter(|path| paths.contains(path)) {
            self.focus = Focus::Entry { path, anchor: None };
        } else if select_first && let Some(path) = paths.first().cloned() {
            self.selection.clear();
            self.selection.insert(path.clone());
            self.focus = Focus::Entry { path: path.clone(), anchor: Some(path) };
        } else {
            self.focus = Focus::None;
        }
        self.selection.retain(|path| paths.contains(path));
    }

    /// Move a recursive search back to its pending debounce phase.
    fn start_walk_phase(&mut self) {
        if let Search::Open { query, .. } = &self.search
            && !query.is_empty()
        {
            let query = query.clone();
            self.search = Search::Open { query, scope: SearchScope::Recursive(SearchPhase::Pending) };
            self.rebuild_visible();
            self.bump_search_generation();
        }
    }

    /// Restart a recursive walk after a change that can alter its hits.
    fn schedule_search_if_recursive(&mut self) {
        if let Search::Open { query, scope } = &self.search
            && !query.is_empty()
            && matches!(scope, SearchScope::Recursive(_))
        {
            self.search = match &self.search {
                Search::Open { query, .. } => {
                    Search::Open { query: query.clone(), scope: SearchScope::Recursive(SearchPhase::Pending) }
                }
                Search::Closed => Search::Closed,
            };
            self.rebuild_visible();
            self.bump_search_generation();
        }
    }

    /// Re-run a pending or ranking filter against the live listing.
    fn rearm_filter(&mut self) -> Effect {
        let Search::Open { query, scope } = &self.search else {
            return Effect::None;
        };
        if query.is_empty() {
            return Effect::None;
        }
        match scope {
            SearchScope::Filter(FilterPhase::Pending) => Effect::ScheduleSearch { generation: self.search_generation },
            SearchScope::Filter(FilterPhase::Ranking { .. }) => {
                let Some(entries) = self.ready_snapshot() else {
                    return Effect::None;
                };
                let listing_generation = self.generation;
                if let Search::Open { scope, .. } = &mut self.search {
                    *scope = SearchScope::Filter(FilterPhase::Ranking { listing_generation });
                }
                Effect::RankFilter { generation: self.search_generation, listing_generation, entries }
            }
            SearchScope::Filter(FilterPhase::Ready) | SearchScope::Recursive(_) => Effect::None,
        }
    }

    /// The walk effect for the current pending recursive search.
    fn effect_after_search(&mut self) -> Effect {
        let Search::Open { query, scope: SearchScope::Recursive(SearchPhase::Pending) } = &self.search else {
            return Effect::None;
        };
        if query.is_empty() { Effect::None } else { Effect::ScheduleSearch { generation: self.search_generation } }
    }

    fn sort_search_hits(&mut self) {
        if let Search::Open { scope: SearchScope::Recursive(SearchPhase::Ready { hits }), .. } = &mut self.search {
            hits.sort_by(|left, right| compare_search_hits(left, right, self.preferences));
        }
    }

    fn restore_focus(&mut self, request: FocusRequest) {
        let paths = self.visible_paths();
        let selected = match request {
            FocusRequest::None => paths.first().cloned(),
            FocusRequest::Skip => None,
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

/// Rank one ready listing for a filter query without mutating the browser.
///
/// The indices point into `entries` and are ordered by directories, match
/// rank, and the active sort. Hidden entries follow the current preference.
#[must_use]
pub fn rank_filtered(entries: &[Entry], query: &str, preferences: Preferences) -> Vec<usize> {
    let mut ranked: Vec<(usize, &Entry, crate::fs::search::Rank)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| preferences.show_hidden || !is_hidden(entry))
        .filter_map(|(index, entry)| match_name(&display_name(&entry.name), query).map(|rank| (index, entry, rank)))
        .collect();
    ranked.sort_by(|(_, left, left_rank), (_, right, right_rank)| {
        kind_rank(left.kind)
            .cmp(&kind_rank(right.kind))
            .then_with(|| crate::fs::search::compare_ranks(left_rank, right_rank))
            .then_with(|| compare_sort_tail(left, right, preferences))
    });
    ranked.into_iter().map(|(index, _, _)| index).collect()
}

fn is_hidden(entry: &Entry) -> bool {
    entry.is_hidden()
}

fn kind_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => 0,
        EntryKind::File | EntryKind::Symlink(_) => 1,
        EntryKind::Other => 2,
    }
}

fn sort_entries(entries: &mut [Entry], preferences: Preferences) {
    entries.sort_by(|left, right| {
        kind_rank(left.kind).cmp(&kind_rank(right.kind)).then_with(|| compare_sort_tail(left, right, preferences))
    });
}

/// The active sort comparator, direction applied, ending with raw name bytes.
fn compare_sort_tail(left: &Entry, right: &Entry, preferences: Preferences) -> Ordering {
    let descending = match preferences.sort {
        SortMode::Name | SortMode::Type => false,
        SortMode::Size | SortMode::Modified => true,
    } ^ (preferences.direction == SortDirection::Descending);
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
    secondary.then_with(|| left.name.as_bytes().cmp(right.name.as_bytes()))
}

/// Compare two recursive hits with directories first, then the match rank,
/// then the active sort, then raw name bytes.
fn compare_search_hits(left: &SearchHit, right: &SearchHit, preferences: Preferences) -> Ordering {
    kind_rank(left.entry.kind)
        .cmp(&kind_rank(right.entry.kind))
        .then_with(|| crate::fs::search::compare_ranks(&left.rank, &right.rank))
        .then_with(|| compare_sort_tail(&left.entry, &right.entry, preferences))
}

#[cfg(test)]
mod tests {
    use super::{
        Browser, Effect, EntryKind, Event, FilterPhase, Focus, FocusMove, FocusRequest, LoadingStage, Location, Phase,
        Preferences, Search, SearchPhase, SearchScope, SortDirection, SortMode, SymlinkKind, ViewMode,
    };
    use crate::fs::listing::{Entry, EntryAccess, ListingError};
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
        }
    }

    fn started(entries: Vec<Entry>) -> Browser {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        assert!(matches!(effect, Effect::Load { .. }));
        let generation = match effect {
            Effect::Load { generation, .. } => generation,
            other => panic!("unexpected effect {other:?}"),
        };
        browser.transition(Event::ListingLoaded { generation, entries });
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
    fn a_launch_leaves_the_listing_unfocused() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        assert!(matches!(browser.phase(), Phase::Loading { focus: FocusRequest::Skip, .. }));
        let generation = generation_of(&effect);

        browser.transition(Event::ListingLoaded { generation, entries: vec![entry("a", EntryKind::File, None)] });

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
    fn stats_patch_carries_the_folder_access() {
        let mut browser =
            started(vec![entry("locked", EntryKind::Directory, None), entry("open", EntryKind::Directory, None)]);
        let generation = browser.listing_generation();
        let update = |name: &str, access: EntryAccess| crate::fs::listing::StatUpdate {
            path: PathBuf::from(name),
            access,
            size: None,
            modified: None,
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
        browser.transition(Event::ListingLoaded { generation, entries: vec![entry("b", EntryKind::File, None)] });

        assert_eq!(browser.focus(), &Focus::None, "no entry is focused");
        assert!(browser.selection().is_empty());
        assert_eq!(browser.visible_entries().len(), 1, "the listing still shows every entry");
    }

    #[test]
    fn focus_first_seeds_a_focus_without_selecting() {
        let mut browser = started(vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)]);
        let effect =
            browser.transition(Event::NavigateUnfocused { location: Location::Directory(PathBuf::from("/other")) });
        let generation = generation_of(&effect);
        browser.transition(Event::ListingLoaded {
            generation,
            entries: vec![entry("a", EntryKind::File, None), entry("b", EntryKind::File, None)],
        });
        assert_eq!(browser.focus(), &Focus::None);

        browser.transition(Event::FocusFirst);

        assert_eq!(browser.focus(), &Focus::Entry { path: PathBuf::from("a"), anchor: None });
        assert!(browser.selection().is_empty(), "seeding focuses, it does not select");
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
    fn a_virtual_location_never_uses_a_recursive_scope() {
        let mut browser = started(vec![entry("a", EntryKind::File, None)]);
        browser.transition(Event::Navigate { location: Location::Recent, selected: None });
        browser.transition(Event::ListingLoaded {
            generation: browser.generation,
            entries: vec![entry("a", EntryKind::File, None)],
        });

        let effect = browser.transition(Event::OpenSearch { query: "a".to_owned(), recursive: true });

        assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the virtual filter ranks on a worker");
        assert!(matches!(search_open(&browser).1, SearchScope::Filter(FilterPhase::Pending)));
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
    fn activation_opens_a_directory_before_a_file() {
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

        let effect = browser.transition(Event::ActivateSearch);

        assert_eq!(
            effect,
            Effect::Navigate { location: Location::Directory(PathBuf::from("cat-dir")), selected: None }
        );
        assert!(matches!(browser.search(), Search::Closed));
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
        let Effect::RankFilter { generation: _, listing_generation, entries } =
            browser.transition(Event::SearchDue { generation: search_generation })
        else {
            panic!("expected a rank job");
        };
        let indices = super::rank_filtered(&entries, "a", prefs());
        let paths: Vec<PathBuf> =
            indices.iter().filter_map(|index| entries.get(*index).map(|entry| entry.path.clone())).collect();
        browser.transition(Event::SetSort(SortMode::Size));
        browser.transition(Event::FilterRanked { generation: search_generation, listing_generation, paths });
        let names: Vec<_> = browser.visible_entries().iter().map(|entry| entry.name.clone()).collect();
        assert_eq!(names, vec![OsString::from("a.txt"), OsString::from("c a.txt")], "only matches, in rank order");
    }

    #[test]
    fn a_selection_on_a_settled_listing_applies_at_once() {
        let mut browser = started(vec![entry("a.txt", EntryKind::File, None), entry("b.txt", EntryKind::File, None)]);
        browser.transition(Event::SetSelection(vec![PathBuf::from("b.txt"), PathBuf::from("a.txt")]));

        assert_eq!(focused(&browser), PathBuf::from("b.txt"), "the supplied order names the focus");
        assert_eq!(browser.selection().len(), 2);
    }

    #[test]
    fn a_selection_waits_for_the_refreshed_listing() {
        let mut browser =
            started(vec![entry("a.txt", EntryKind::File, None), entry("a (copy).txt", EntryKind::File, None)]);
        let generation = generation_of(&browser.transition(Event::Refresh));
        assert_eq!(browser.transition(Event::SetSelection(vec![PathBuf::from("a (copy).txt")])), Effect::None);
        browser.transition(Event::ListingLoaded {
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
        browser.transition(Event::ListingLoaded {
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
        browser.transition(Event::ListingLoaded {
            generation,
            entries: vec![entry("a.txt", EntryKind::File, None), entry("b.txt", EntryKind::File, None)],
        });

        assert_eq!(browser.selection().len(), 1);
        assert!(browser.selection().contains(&PathBuf::from("a.txt")));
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
        let listing = browser.generation;
        let _ = browser.transition(Event::SearchDue { generation: search });
        browser.transition(Event::SetSort(SortMode::Size));
        browser.transition(Event::FilterRanked {
            generation: search,
            listing_generation: listing,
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

        // The new query is pending, so the old hits are frozen as indices.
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
    fn a_pending_filter_rearms_after_the_listing_lands() {
        let (mut browser, effect) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs());
        let generation = generation_of(&effect);
        browser.transition(Event::OpenSearch { query: "cat".to_owned(), recursive: false });
        let effect = browser
            .transition(Event::ListingLoaded { generation, entries: vec![entry("cat.txt", EntryKind::File, None)] });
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
            let effect = browser.transition(Event::ListingLoaded {
                generation,
                entries: vec![entry("cat.txt", EntryKind::File, None)],
            });
            assert!(matches!(effect, Effect::ScheduleSearch { .. }), "the filter re-arms after reload ({ranking})");
        }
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
}
