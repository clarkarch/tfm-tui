//! Browser data model: the phase, focus, selection, search, event, and effect
//! types the state machine transitions between.
//!
//! They live apart from the state machine so `mod.rs` stays inside its size
//! budget. `browser` re-exports them unchanged.

use crate::fs::listing::{Entry, ListingError};
use crate::fs::location::Location;
use crate::fs::search::{SearchError, SearchHit, SearchOutcome};
use std::path::PathBuf;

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
    /// Pages of a directory read have arrived and more may follow.
    Streaming {
        /// The focus request the first page applied.
        focus: FocusRequest,
        /// The sorted pages received so far, hidden ones included.
        entries: std::sync::Arc<[Entry]>,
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
    First,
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
            // `mtime` is the legacy spelling written by the old config.
            "modified" | "mtime" => Some(Self::Modified),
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

    /// The human-readable label shown beside this mode.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Modified",
            Self::Type => "Type",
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

    /// The human-readable label shown beside this direction.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ascending => "Ascending",
            Self::Descending => "Descending",
        }
    }
}

/// Plain browsing preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

/// One browsing preference changed from a Settings row.
///
/// The row edits the global config default, so the runtime applies the change
/// to every tab while each tab keeps its other preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserPreferenceChange {
    /// Adopt one file view.
    View(ViewMode),
    /// Show or hide dotfiles.
    ShowHidden(bool),
    /// Choose one sort mode.
    Sort(SortMode),
    /// Choose one sort direction.
    SortDirection(SortDirection),
    /// Set the grid zoom level.
    Zoom(i8),
}

impl BrowserPreferenceChange {
    /// Apply this one change, leaving every other preference untouched.
    pub const fn apply(self, preferences: &mut Preferences) {
        match self {
            Self::View(view) => preferences.view = view,
            Self::ShowHidden(show) => preferences.show_hidden = show,
            Self::Sort(sort) => preferences.sort = sort,
            Self::SortDirection(direction) => preferences.direction = direction,
            Self::Zoom(zoom) => preferences.zoom = zoom,
        }
    }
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
    /// A worker is walking the subtree, with the hits that have arrived.
    Walking {
        /// The ranked hits received so far, capped like the settle.
        hits: Vec<SearchHit>,
        /// Entries visited by the walk so far.
        visited: usize,
    },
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
    /// One page of a directory read arrived.
    ListingBatch {
        /// The generation of the read.
        generation: u64,
        /// The entries in this page.
        entries: Vec<Entry>,
        /// Whether the read is complete, so the stream closes.
        done: bool,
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
    /// Focus one entry and anchor it without changing the selection, so a
    /// drag keeps a multi-selection the click would have collapsed.
    FocusAt {
        /// The focused entry.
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
    /// Replace every preference; the bool seeds a first entry when unfocused.
    ResetPreferences(Preferences, bool),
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
    /// One streamed batch of recursive hits.
    SearchBatch {
        /// The stamped search generation.
        generation: u64,
        /// The hits found since the last batch.
        hits: Vec<SearchHit>,
        /// Entries visited by the walk so far.
        visited: usize,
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
    /// The focused archive member is a file, not a directory.
    OpenArchiveMember {
        /// The archive file.
        archive: PathBuf,
        /// The member path relative to the archive root.
        member: PathBuf,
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
pub(super) enum VisibleSet {
    /// The hidden-filtered phase listing, in sort order.
    #[default]
    All,
    /// Matching phase entries, as indices into the ready listing.
    Filtered(Vec<usize>),
    /// The recursive hits.
    Hits,
    /// Recursive hits frozen while a new query or filter is prepared. They
    /// keep their own entries even when their paths are outside the open
    /// folder's listing.
    FrozenHits(Vec<SearchHit>),
}
