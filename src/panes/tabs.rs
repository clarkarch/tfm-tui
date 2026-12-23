//! Browser-style tabs for one pane.
//!
//! A tab owns one complete browser snapshot, its navigation history, and its
//! scroll memory, so switching tabs is a single whole-value swap instead of a
//! copy of a few fields between the pane and the active tab. The set keeps its
//! first tab in a dedicated field and the rest in a vector, so it is non-empty
//! by construction and the active index always names an existing tab.
//!
//! ## States
//!
//! - `TabSet` always holds at least one tab. `active` names one of them.
//!
//! ## Events
//!
//! - `Open` inserts a prepared tab right of the active one and activates it.
//! - `Select` activates an existing tab.
//! - `Next` and `Previous` cycle, wrapping.
//! - `Close` and `CloseActive` remove a tab.
//! - `Move` reorders one tab, keeping the active tab's identity.
//! - `Adopt` replaces the set with a sanitized restored list.
//!
//! ## Effects
//!
//! - `None` when the event changes nothing.
//! - `Changed` when the set changed without a new active tab.
//! - `Activated` when the active tab moved.
//! - `LastTabClosed` when a close would empty the set; nothing changes and the
//!   caller decides whether that quits or closes the pane.
//!
//! ## Invariants
//!
//! 1. A `TabSet` always has at least one tab, so `active()` never returns an
//!    option.
//! 2. `active` names an existing tab after every transition.
//! 3. A new tab is inserted immediately right of the active tab and becomes
//!    active.
//! 4. Closing a tab before the active index shifts the active index left by
//!    one; closing the active tab selects its right neighbor, or the new last
//!    tab.
//! 5. Closing the only tab returns `TabClose::Last` and changes nothing.
//! 6. `Next` and `Previous` wrap, and both are no-ops with one tab.
//! 7. An adopted document never produces an empty set: an empty list keeps the
//!    current set, and an out-of-range active index clamps into range.
//! 8. Inactive tabs keep their browser, history, selection, search, and scroll
//!    untouched.
//! 9. A move never changes which tab is active: if the active tab moves,
//!    `active` follows it; if another tab crosses it, `active` shifts by one.

use crate::browser::Browser;
use crate::browser::history::{History, HistoryEvent};

/// A stable identity for one tab inside its set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TabId(u64);

impl TabId {
    /// The raw counter value, for logging and tests.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// What the file view last scrolled to for one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollMemory {
    top: u32,
}

impl ScrollMemory {
    /// A memory at the given vertical offset in cells.
    #[must_use]
    pub const fn new(top: u32) -> Self {
        Self { top }
    }

    /// The remembered vertical offset in cells.
    #[must_use]
    pub const fn top(self) -> u32 {
        self.top
    }

    /// Record a new vertical offset.
    pub fn set_top(&mut self, top: u32) {
        self.top = top;
    }
}

/// The prepared pieces of a tab before the set assigns its identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSeed {
    browser: Browser,
    history: History,
    scroll: ScrollMemory,
}

impl TabSeed {
    /// A tab at one browser snapshot and history, scrolled to the top.
    #[must_use]
    pub const fn new(browser: Browser, history: History) -> Self {
        Self { browser, history, scroll: ScrollMemory::new(0) }
    }

    /// Keep a scroll memory with the tab.
    #[must_use]
    pub const fn with_scroll(mut self, scroll: ScrollMemory) -> Self {
        self.scroll = scroll;
        self
    }
}

/// One tab: a complete browser snapshot, its history, and its scroll memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    id: TabId,
    browser: Browser,
    history: History,
    scroll: ScrollMemory,
}

impl Tab {
    /// The tab's identity inside its set.
    #[must_use]
    pub const fn id(&self) -> TabId {
        self.id
    }

    /// The browser snapshot.
    #[must_use]
    pub const fn browser(&self) -> &Browser {
        &self.browser
    }

    /// The browser snapshot, mutably.
    pub const fn browser_mut(&mut self) -> &mut Browser {
        &mut self.browser
    }

    /// The navigation history.
    #[must_use]
    pub const fn history(&self) -> &History {
        &self.history
    }

    /// The navigation history, mutably.
    pub const fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }

    /// The scroll memory.
    #[must_use]
    pub const fn scroll(&self) -> ScrollMemory {
        self.scroll
    }

    /// The scroll memory, mutably.
    pub const fn scroll_mut(&mut self) -> &mut ScrollMemory {
        &mut self.scroll
    }
}

/// One event applied to a tab set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabEvent {
    /// Insert a prepared tab right of the active one and activate it.
    Open(Box<TabSeed>),
    /// Activate an existing tab.
    Select {
        /// The flat tab index.
        index: usize,
    },
    /// Cycle to the next tab, wrapping.
    Next,
    /// Cycle to the previous tab, wrapping.
    Previous,
    /// Close one tab.
    Close {
        /// The flat tab index.
        index: usize,
    },
    /// Close the active tab.
    CloseActive,
    /// Move the tab at `from` to `to`, keeping the active tab active.
    Move {
        /// The tab's current flat index.
        from: usize,
        /// The flat index it takes after the move.
        to: usize,
    },
    /// Replace the set with a restored list.
    Adopt {
        /// The restored tabs, sanitized by the caller.
        seeds: Vec<TabSeed>,
        /// The requested active index, clamped here.
        active: usize,
    },
}

/// What one transition did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabEffect {
    /// Nothing changed.
    None,
    /// The set changed.
    Changed,
    /// The active tab moved to this index.
    Activated {
        /// The new active index.
        index: usize,
    },
    /// A close would empty the set, so the caller decides what happens.
    LastTabClosed,
}

/// The outcome of closing a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabClose {
    /// The tab was removed.
    Closed,
    /// The close would empty the set, so nothing changed.
    Last,
}

/// The tabs of one pane, never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSet {
    first: Tab,
    rest: Vec<Tab>,
    active: usize,
    next_id: u64,
}

impl TabSet {
    /// A set with one tab.
    ///
    /// The history must already name an entry: the session writer persists a
    /// tab's history list, and the reader drops a tab with an empty one, so an
    /// empty history could never round-trip. Startup seeds it from the launch
    /// location.
    #[must_use]
    pub fn new(browser: Browser, history: History) -> Self {
        debug_assert!(
            !matches!(&history, History::Empty),
            "a tab's history must name an entry so the session writer can round-trip it"
        );
        let first = Tab { id: TabId(0), browser, history, scroll: ScrollMemory::new(0) };
        Self { first, rest: Vec::new(), active: 0, next_id: 1 }
    }

    /// The number of tabs, always at least one.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rest.len().saturating_add(1)
    }

    /// Whether the set has no tab. Always false; kept for collection-style
    /// callers that pair it with `len`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        false
    }

    /// The active flat index.
    #[must_use]
    pub const fn active_index(&self) -> usize {
        self.active
    }

    /// The active tab.
    ///
    /// The storage lookup is unreachable by construction: every transition
    /// keeps `active` inside the set, and the fields are private.
    #[must_use]
    #[allow(clippy::indexing_slicing, reason = "invariant 2: active always names an existing tab")]
    pub fn active(&self) -> &Tab {
        if self.active == 0 { &self.first } else { &self.rest[self.active - 1] }
    }

    /// The active tab, mutably.
    #[allow(clippy::indexing_slicing, reason = "invariant 2: active always names an existing tab")]
    pub fn active_mut(&mut self) -> &mut Tab {
        if self.active == 0 { &mut self.first } else { &mut self.rest[self.active - 1] }
    }

    /// The tab at one flat index.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&Tab> {
        if index == 0 { Some(&self.first) } else { self.rest.get(index - 1) }
    }

    /// Every tab in strip order.
    pub fn iter(&self) -> impl Iterator<Item = &Tab> {
        std::iter::once(&self.first).chain(self.rest.iter())
    }

    /// Every tab in strip order, mutably.
    ///
    /// The active index is left alone, so a caller that edits each tab keeps
    /// the same tab in the foreground.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        std::iter::once(&mut self.first).chain(self.rest.iter_mut())
    }

    /// The active tab's browser.
    #[must_use]
    pub fn browser(&self) -> &Browser {
        self.active().browser()
    }

    /// The active tab's browser, mutably.
    pub fn browser_mut(&mut self) -> &mut Browser {
        self.active_mut().browser_mut()
    }

    /// The active tab's history.
    #[must_use]
    pub fn history(&self) -> &History {
        self.active().history()
    }

    /// The active tab's history, mutably.
    pub fn history_mut(&mut self) -> &mut History {
        self.active_mut().history_mut()
    }

    /// The active tab's scroll memory.
    #[must_use]
    pub fn scroll(&self) -> ScrollMemory {
        self.active().scroll()
    }

    /// The active tab's scroll memory, mutably.
    pub fn scroll_mut(&mut self) -> &mut ScrollMemory {
        self.active_mut().scroll_mut()
    }

    /// A copy of this set whose tabs keep their browser and scroll memory but
    /// restart history at their current location.
    ///
    /// This is what a first dual-pane enable puts in the second pane: it opens
    /// where the active pane is, with nowhere stale to go back to.
    #[must_use]
    pub fn seeded_from(&self) -> Self {
        let seed = |tab: &Tab| {
            let browser = tab.browser.clone();
            let mut history = History::new();
            history.transition(HistoryEvent::Visit { location: browser.location().clone(), selected: None });
            Tab { id: tab.id, browser, history, scroll: tab.scroll }
        };
        Self {
            first: seed(&self.first),
            rest: self.rest.iter().map(seed).collect(),
            active: self.active,
            next_id: self.next_id,
        }
    }

    /// Apply one event and report what changed.
    pub fn transition(&mut self, event: TabEvent) -> TabEffect {
        match event {
            TabEvent::Open(seed) => {
                let seed = *seed;
                let index = self.insert_right(seed);
                self.active = index;
                TabEffect::Activated { index }
            }
            TabEvent::Select { index } => self.select(index),
            TabEvent::Next => self.step(true),
            TabEvent::Previous => self.step(false),
            TabEvent::Close { index } => {
                if index >= self.len() {
                    return TabEffect::None;
                }
                match self.close(index) {
                    TabClose::Closed => TabEffect::Changed,
                    TabClose::Last => TabEffect::LastTabClosed,
                }
            }
            TabEvent::CloseActive => match self.close(self.active) {
                TabClose::Closed => TabEffect::Changed,
                TabClose::Last => TabEffect::LastTabClosed,
            },
            TabEvent::Move { from, to } => self.move_tab(from, to),
            TabEvent::Adopt { seeds, active } => self.adopt(seeds, active),
        }
    }

    /// Insert a tab right of the active one and return its flat index.
    fn insert_right(&mut self, seed: TabSeed) -> usize {
        let tab = Tab { id: TabId(self.next_id), browser: seed.browser, history: seed.history, scroll: seed.scroll };
        self.next_id = self.next_id.saturating_add(1);
        let index = self.active.saturating_add(1);
        self.rest.insert(index - 1, tab);
        index
    }

    /// Activate an existing tab.
    fn select(&mut self, index: usize) -> TabEffect {
        if index >= self.len() || index == self.active {
            return TabEffect::None;
        }
        self.active = index;
        TabEffect::Activated { index }
    }

    /// Cycle one tab, wrapping, forward or backward.
    fn step(&mut self, forward: bool) -> TabEffect {
        let len = self.len();
        if len <= 1 {
            return TabEffect::None;
        }
        let index = if forward {
            if self.active.saturating_add(1) >= len { 0 } else { self.active.saturating_add(1) }
        } else if self.active == 0 {
            len.saturating_sub(1)
        } else {
            self.active.saturating_sub(1)
        };
        self.active = index;
        TabEffect::Activated { index }
    }

    /// Remove one tab, keeping the set non-empty and the active index valid.
    fn close(&mut self, index: usize) -> TabClose {
        if self.len() == 1 {
            return TabClose::Last;
        }
        if index == 0 {
            if let Some(promoted) = self.rest.first().cloned() {
                self.first = promoted;
                self.rest.remove(0);
            }
        } else {
            self.rest.remove(index - 1);
        }
        if index < self.active {
            self.active = self.active.saturating_sub(1);
        } else if index == self.active {
            self.active = self.active.min(self.len().saturating_sub(1));
        }
        TabClose::Closed
    }

    /// Reorder one tab without changing which tab is active.
    fn move_tab(&mut self, from: usize, to: usize) -> TabEffect {
        let len = self.len();
        if from >= len || to >= len || from == to {
            return TabEffect::None;
        }
        let tab = self.take(from);
        self.insert_at(to, tab);
        // The active index follows the tab it names: a moved active tab lands
        // at `to`, and any tab crossing it shifts it by one.
        self.active = if from == self.active {
            to
        } else if from < self.active && to >= self.active {
            self.active.saturating_sub(1)
        } else if from > self.active && to <= self.active {
            self.active.saturating_add(1)
        } else {
            self.active
        };
        TabEffect::Changed
    }

    /// Remove and return one tab.
    ///
    /// The caller guarantees the set holds more than one tab, so promoting the
    /// first stored tab always leaves the set non-empty.
    fn take(&mut self, index: usize) -> Tab {
        if index == 0 {
            debug_assert!(!self.rest.is_empty(), "taking the first tab requires a second stored tab");
            let promoted = self.rest.remove(0);
            std::mem::replace(&mut self.first, promoted)
        } else {
            self.rest.remove(index - 1)
        }
    }

    /// Insert one tab at a flat index.
    fn insert_at(&mut self, index: usize, tab: Tab) {
        if index == 0 {
            let displaced = std::mem::replace(&mut self.first, tab);
            self.rest.insert(0, displaced);
        } else {
            self.rest.insert(index - 1, tab);
        }
    }

    /// Replace the set with a restored list.
    fn adopt(&mut self, seeds: Vec<TabSeed>, active: usize) -> TabEffect {
        if seeds.is_empty() {
            return TabEffect::None;
        }
        let mut next_id = 0;
        let tabs = seeds.into_iter().map(|seed| {
            let tab = Tab { id: TabId(next_id), browser: seed.browser, history: seed.history, scroll: seed.scroll };
            next_id = next_id.saturating_add(1);
            tab
        });
        let mut tabs = tabs.collect::<Vec<_>>().into_iter();
        let Some(first) = tabs.next() else {
            return TabEffect::None;
        };
        self.first = first;
        self.rest = tabs.collect();
        self.next_id = next_id;
        self.active = active.min(self.len().saturating_sub(1));
        TabEffect::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::{ScrollMemory, TabEffect, TabEvent, TabSeed, TabSet};
    use crate::browser::history::{History, HistoryEvent};
    use crate::browser::{Browser, Event, Preferences};
    use crate::fs::location::Location;
    use std::path::PathBuf;

    fn prefs() -> Preferences {
        Preferences {
            show_hidden: false,
            sort: crate::browser::SortMode::Name,
            direction: crate::browser::SortDirection::Ascending,
            zoom: 0,
            view: crate::browser::ViewMode::Grid,
        }
    }

    fn browser(path: &str) -> Browser {
        let (browser, _effect) = Browser::start(Location::Directory(PathBuf::from(path)), prefs());
        browser
    }

    fn history(path: &str) -> History {
        let mut history = History::new();
        history.transition(HistoryEvent::Visit { location: Location::Directory(PathBuf::from(path)), selected: None });
        history
    }

    fn seed(path: &str) -> TabSeed {
        TabSeed::new(browser(path), history(path))
    }

    fn set(paths: &[&str]) -> TabSet {
        let mut paths = paths.iter();
        let Some(first) = paths.next() else {
            return TabSet::new(browser("/first"), history("/first"));
        };
        let mut set = TabSet::new(browser(first), history(first));
        for path in paths {
            set.transition(TabEvent::Open(Box::new(seed(path))));
        }
        set
    }

    fn location_of(browser: &Browser) -> PathBuf {
        match browser.location() {
            Location::Directory(path) => path.clone(),
            other => PathBuf::from(other.label()),
        }
    }

    #[test]
    fn a_set_always_holds_at_least_one_tab() {
        let set = TabSet::new(browser("/only"), history("/only"));
        assert_eq!(set.len(), 1);
        assert!(!set.is_empty());
        assert_eq!(set.active_index(), 0);
        assert_eq!(location_of(set.browser()), PathBuf::from("/only"));
        assert_eq!(set.active().id().value(), 0);
    }

    #[test]
    fn a_new_tab_inserts_right_of_the_active_one_and_activates_it() {
        let mut set = set(&["/a", "/b", "/c"]);
        set.transition(TabEvent::Select { index: 0 });

        assert_eq!(set.transition(TabEvent::Open(Box::new(seed("/new")))), TabEffect::Activated { index: 1 });
        let paths: Vec<PathBuf> = set.iter().map(|tab| location_of(tab.browser())).collect();
        assert_eq!(paths, vec![PathBuf::from("/a"), PathBuf::from("/new"), PathBuf::from("/b"), PathBuf::from("/c")]);
        assert_eq!(set.active_index(), 1);
    }

    #[test]
    fn closing_before_the_active_tab_shifts_it_left() {
        let mut set = set(&["/a", "/b", "/c"]);
        set.transition(TabEvent::Select { index: 2 });

        assert_eq!(set.transition(TabEvent::Close { index: 0 }), TabEffect::Changed);
        assert_eq!(set.len(), 2);
        assert_eq!(set.active_index(), 1);
        assert_eq!(location_of(set.browser()), PathBuf::from("/c"));
    }

    #[test]
    fn closing_the_active_tab_picks_the_right_neighbor_then_the_last() {
        let mut set = set(&["/a", "/b", "/c"]);
        set.transition(TabEvent::Select { index: 1 });

        assert_eq!(set.transition(TabEvent::CloseActive), TabEffect::Changed);
        assert_eq!(location_of(set.browser()), PathBuf::from("/c"));

        assert_eq!(set.transition(TabEvent::CloseActive), TabEffect::Changed);
        assert_eq!(location_of(set.browser()), PathBuf::from("/a"));
        assert_eq!(set.active_index(), 0);
    }

    #[test]
    fn closing_the_only_tab_returns_last_and_changes_nothing() {
        let mut set = TabSet::new(browser("/only"), history("/only"));
        let before = set.clone();

        assert_eq!(set.transition(TabEvent::CloseActive), TabEffect::LastTabClosed);
        assert_eq!(set, before);
        assert_eq!(set.transition(TabEvent::Close { index: 0 }), TabEffect::LastTabClosed);
        assert_eq!(set, before);
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn an_out_of_range_close_changes_nothing() {
        let mut set = set(&["/a", "/b"]);
        let before = set.clone();
        assert_eq!(set.transition(TabEvent::Close { index: 9 }), TabEffect::None);
        assert_eq!(set, before);
    }

    #[test]
    fn next_and_previous_wrap_and_no_op_with_one_tab() {
        let mut one = TabSet::new(browser("/only"), history("/only"));
        assert_eq!(one.transition(TabEvent::Next), TabEffect::None);
        assert_eq!(one.transition(TabEvent::Previous), TabEffect::None);

        let mut set = set(&["/a", "/b", "/c"]);
        set.transition(TabEvent::Select { index: 2 });
        assert_eq!(set.transition(TabEvent::Next), TabEffect::Activated { index: 0 });
        assert_eq!(set.transition(TabEvent::Previous), TabEffect::Activated { index: 2 });
        assert_eq!(set.transition(TabEvent::Previous), TabEffect::Activated { index: 1 });
    }

    #[test]
    fn selecting_the_active_tab_or_a_missing_one_changes_nothing() {
        let mut set = set(&["/a", "/b"]);
        set.transition(TabEvent::Select { index: 0 });
        assert_eq!(set.transition(TabEvent::Select { index: 0 }), TabEffect::None);
        assert_eq!(set.transition(TabEvent::Select { index: 8 }), TabEffect::None);
        assert_eq!(set.active_index(), 0);
    }

    #[test]
    fn adopt_clamps_the_active_index_and_refuses_an_empty_list() {
        let mut set = set(&["/a"]);
        let before = set.clone();

        assert_eq!(set.transition(TabEvent::Adopt { seeds: Vec::new(), active: 3 }), TabEffect::None);
        assert_eq!(set, before, "an empty adopt keeps the current set");

        let restored = vec![seed("/x"), seed("/y")];
        assert_eq!(set.transition(TabEvent::Adopt { seeds: restored, active: 9 }), TabEffect::Changed);
        assert_eq!(set.len(), 2);
        assert_eq!(set.active_index(), 1);
        assert_eq!(location_of(set.browser()), PathBuf::from("/y"));
    }

    #[test]
    fn moving_the_active_tab_keeps_it_active_at_its_new_index() {
        let mut set = set(&["/a", "/b", "/c", "/d"]);
        set.transition(TabEvent::Select { index: 1 });
        let id = set.active().id();

        assert_eq!(set.transition(TabEvent::Move { from: 1, to: 3 }), TabEffect::Changed);

        assert_eq!(set.active_index(), 3);
        assert_eq!(set.active().id(), id, "the same tab stays active");
        let paths: Vec<PathBuf> = set.iter().map(|tab| location_of(tab.browser())).collect();
        assert_eq!(paths, vec![PathBuf::from("/a"), PathBuf::from("/c"), PathBuf::from("/d"), PathBuf::from("/b")]);
    }

    #[test]
    fn moving_a_tab_from_before_active_to_after_it_shifts_active_left() {
        let mut set = set(&["/a", "/b", "/c", "/d"]);
        set.transition(TabEvent::Select { index: 2 });
        let id = set.active().id();

        assert_eq!(set.transition(TabEvent::Move { from: 0, to: 3 }), TabEffect::Changed);

        assert_eq!(set.active_index(), 1);
        assert_eq!(set.active().id(), id, "the same tab stays active");
    }

    #[test]
    fn moving_a_tab_from_after_active_to_before_it_shifts_active_right() {
        let mut set = set(&["/a", "/b", "/c", "/d"]);
        set.transition(TabEvent::Select { index: 1 });
        let id = set.active().id();

        assert_eq!(set.transition(TabEvent::Move { from: 3, to: 0 }), TabEffect::Changed);

        assert_eq!(set.active_index(), 2);
        assert_eq!(set.active().id(), id, "the same tab stays active");
    }

    #[test]
    fn a_move_onto_itself_or_out_of_range_changes_nothing() {
        let mut set = set(&["/a", "/b", "/c"]);
        set.transition(TabEvent::Select { index: 1 });
        let before = set.clone();

        assert_eq!(set.transition(TabEvent::Move { from: 1, to: 1 }), TabEffect::None);
        assert_eq!(set.transition(TabEvent::Move { from: 0, to: 9 }), TabEffect::None);
        assert_eq!(set.transition(TabEvent::Move { from: 9, to: 0 }), TabEffect::None);
        assert_eq!(set, before);
    }

    #[test]
    fn a_seeded_copy_keeps_the_tabs_and_restarts_history() {
        let mut set = set(&["/a", "/b"]);
        set.transition(TabEvent::Select { index: 1 });
        let seeded = set.seeded_from();

        assert_eq!(seeded.len(), 2);
        assert_eq!(seeded.active_index(), 1);
        let paths: Vec<PathBuf> = seeded.iter().map(|tab| location_of(tab.browser())).collect();
        assert_eq!(paths, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        for tab in seeded.iter() {
            assert_eq!(tab.history().entries().len(), 1, "the seed has one entry");
            assert!(!tab.history().can_back(), "nowhere stale to go back to");
        }
    }

    #[test]
    fn switching_tabs_keeps_each_snapshot_intact() {
        let mut set = TabSet::new(browser("/a"), history("/a"));
        set.transition(TabEvent::Open(Box::new(seed("/b"))));
        // Configure the second tab, then leave and return.
        set.browser_mut().transition(Event::SetView(crate::browser::ViewMode::List));
        set.browser_mut().transition(Event::ZoomIn);
        set.browser_mut().transition(Event::SetSort(crate::browser::SortMode::Size));
        set.browser_mut().transition(Event::OpenSearch { query: "needle".to_owned(), recursive: false });
        set.scroll_mut().set_top(40);

        set.transition(TabEvent::Previous);
        assert_eq!(set.browser().preferences().view, crate::browser::ViewMode::Grid);
        assert_eq!(set.browser().preferences().zoom, 0);
        assert_eq!(set.browser().query(), None);
        assert_eq!(set.scroll().top(), 0);

        set.transition(TabEvent::Next);
        assert_eq!(set.browser().preferences().view, crate::browser::ViewMode::List);
        assert_eq!(set.browser().preferences().zoom, 1);
        assert_eq!(set.browser().preferences().sort, crate::browser::SortMode::Size);
        assert_eq!(set.browser().query(), Some("needle"));
        assert_eq!(set.scroll().top(), 40);
    }

    #[test]
    fn a_late_listing_page_lands_in_its_own_tab_only() {
        use crate::browser::{Effect, Phase};
        use crate::fs::listing::{Entry, EntryAccess, EntryKind};
        use std::ffi::OsString;

        let (first, effect) = Browser::start(Location::Directory(PathBuf::from("/a")), prefs());
        let generation = match effect {
            Effect::Load { generation, .. } => generation,
            other => panic!("expected a load effect, got {other:?}"),
        };
        let mut second = browser("/b");
        second.transition(Event::SetView(crate::browser::ViewMode::List));

        let mut set = TabSet::new(first, history("/a"));
        set.transition(TabEvent::Open(Box::new(TabSeed::new(second, history("/b")))));
        set.transition(TabEvent::Previous);

        let entry = Entry {
            path: PathBuf::from("/a/file"),
            name: OsString::from("file"),
            kind: EntryKind::File,
            access: EntryAccess::Writable,
            executable: false,
            size: None,
            modified: None,
        };
        set.browser_mut().transition(Event::ListingBatch { generation, entries: vec![entry], done: true });
        assert!(matches!(set.browser().phase(), Phase::Ready { .. }));

        set.transition(TabEvent::Next);
        assert_eq!(set.browser().preferences().view, crate::browser::ViewMode::List);
        assert!(matches!(set.browser().phase(), Phase::Loading { .. }), "the other tab never saw the page");
    }

    #[test]
    fn scroll_memory_is_a_plain_value() {
        let mut scroll = ScrollMemory::new(3);
        assert_eq!(scroll.top(), 3);
        scroll.set_top(9);
        assert_eq!(scroll.top(), 9);
        assert_eq!(ScrollMemory::default().top(), 0);
        let seeded = TabSeed::new(browser("/a"), history("/a")).with_scroll(scroll);
        let mut set = TabSet::new(browser("/b"), history("/b"));
        set.transition(TabEvent::Open(Box::new(seeded)));
        assert_eq!(set.scroll().top(), 9);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a tab's history must name an entry")]
    fn a_tab_cannot_start_with_an_empty_history() {
        let _ = TabSet::new(browser("/only"), History::new());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "taking the first tab requires a second stored tab")]
    fn taking_the_first_tab_requires_a_second_one() {
        let mut set = TabSet::new(browser("/only"), history("/only"));
        let _ = set.take(0);
    }
}
