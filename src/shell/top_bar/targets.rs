//! The click and hover targets the top bar reports.

use crate::browser::SortMode;
use crate::fs::location::Location;

/// One top-bar navigation button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavButton {
    /// Go back in history.
    Back,
    /// Go forward in history.
    Forward,
}

/// A click target inside the top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TopBarClick {
    /// The back button.
    Back,
    /// The forward button.
    Forward,
    /// The sort control.
    Sort,
    /// The search control.
    Search,
    /// One breadcrumb's typed target, captured when the crumb was built so a
    /// queued click cannot resolve against a rebuilt crumb list.
    Crumb(Location),
    /// One sort-popup row.
    SortRow(SortMode),
}

/// A hover target inside the top bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopBarHover {
    /// The back button.
    Back,
    /// The forward button.
    Forward,
    /// The sort control.
    Sort,
    /// The search control.
    Search,
    /// One breadcrumb, guarded by its rebuild generation.
    Crumb {
        /// The generation the crumb was built with.
        generation: u64,
        /// The crumb index.
        index: usize,
    },
    /// One sort-popup row.
    SortRow(SortMode),
}
