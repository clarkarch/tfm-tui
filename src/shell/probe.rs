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
}

/// Reset the grid counters for a freshly built adapter.
pub(crate) fn reset_grid() {
    GRID.set((0, 0, 0));
}

/// Reset the list counters for a freshly built adapter.
pub(crate) fn reset_list() {
    LIST.set((0, 0, 0));
}

/// Record the mounted count, pool length, and bound of the grid.
pub(crate) fn write_grid(mounted: usize, pool: usize, bound: usize) {
    GRID.set((mounted, pool, bound));
}

/// Record the mounted count, pool length, and bound of the list.
pub(crate) fn write_list(mounted: usize, pool: usize, bound: usize) {
    LIST.set((mounted, pool, bound));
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
