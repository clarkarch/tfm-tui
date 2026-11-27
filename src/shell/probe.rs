//! The mounted-slot counters the integration tests read.
//!
//! An integration test cannot see adapter internals, so each file view writes
//! its mounted count, pool length, and pool bound to a thread-local cell.
//! `TestApp` runs one app per test thread, so the cells never cross tests.
//! `GridView::new` and `ListView::new` reset them, and both sync paths and both
//! scroll hooks write them after every apply and every sync.
//!
//! The numbers are already known to the adapters; they are not domain state.

use std::cell::Cell;

/// How many rows each file view mounted, pooled, and may pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MountCounts {
    /// Mounted grid tiles.
    pub grid_mounted: usize,
    /// Grid slots in the pool.
    pub grid_pool: usize,
    /// Grid pool bound for the current geometry and toggle.
    pub grid_bound: usize,
    /// Mounted list rows.
    pub list_mounted: usize,
    /// List rows in the pool.
    pub list_pool: usize,
    /// List pool bound for the current geometry and toggle.
    pub list_bound: usize,
}

thread_local! {
    static GRID: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
    static LIST: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
    static SCROLL_REPORTS: Cell<u32> = const { Cell::new(0) };
    static GRID_TICKER: Cell<bool> = const { Cell::new(false) };
    static LIST_TICKER: Cell<bool> = const { Cell::new(false) };
}

/// Reset the grid counters for a freshly built adapter.
pub(crate) fn reset_grid() {
    GRID.set((0, 0, 0));
    SCROLL_REPORTS.set(0);
    GRID_TICKER.set(false);
}

/// Reset the list counters for a freshly built adapter.
pub(crate) fn reset_list() {
    LIST.set((0, 0, 0));
    LIST_TICKER.set(false);
}

/// Record the mounted count, pool length, and bound of the grid.
pub(crate) fn write_grid(mounted: usize, pool: usize, bound: usize) {
    GRID.set((mounted, pool, bound));
}

/// Record the mounted count, pool length, and bound of the list.
pub(crate) fn write_list(mounted: usize, pool: usize, bound: usize) {
    LIST.set((mounted, pool, bound));
}

/// Record one `FileViewScrolled` report.
pub(crate) fn note_scroll_report() {
    SCROLL_REPORTS.set(SCROLL_REPORTS.get().saturating_add(1));
}

/// How many scroll reports this test thread queued.
#[must_use]
pub fn scroll_reports() -> u32 {
    SCROLL_REPORTS.get()
}

/// Record whether the grid ticker runs.
pub(crate) fn set_grid_ticker(running: bool) {
    GRID_TICKER.set(running);
}

/// Record whether the list ticker runs.
pub(crate) fn set_list_ticker(running: bool) {
    LIST_TICKER.set(running);
}

/// Whether the grid ticker runs this test thread.
#[must_use]
pub fn grid_ticker() -> bool {
    GRID_TICKER.get()
}

/// Whether the list ticker runs this test thread.
#[must_use]
pub fn list_ticker() -> bool {
    LIST_TICKER.get()
}

/// The latest mount counts of this test thread.
///
/// Both views are reported even when only one is active, so a test can assert
/// that a hidden view kept its own window.
#[must_use]
pub fn mount_counts() -> MountCounts {
    let (grid_mounted, grid_pool, grid_bound) = GRID.get();
    let (list_mounted, list_pool, list_bound) = LIST.get();
    MountCounts { grid_mounted, grid_pool, grid_bound, list_mounted, list_pool, list_bound }
}
