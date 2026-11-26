//! The mounted-row window for one file view.
//!
//! The window is the only authority for which absolute entry indices may be
//! mounted. The adapter never computes a range: it asks for an effect, applies
//! it, and mounts exactly [`RowWindow::rows`].
//!
//! ## States
//!
//! - `Empty { windowed }` holds zero rows and remembers the windowing toggle,
//!   so the first rows that appear land in the right state.
//! - `Full { total }` is windowing off. Every row in `0..total` is mounted and
//!   scroll moves do not change the window.
//! - `Sliding { first, count }` is windowing on. The window is
//!   `first..first + count`, overscan included, and is always clamped to the
//!   listing.
//!
//! ## Events
//!
//! - `Follow` reports the live scroll position, viewport height, and total
//!   rows after a scroll move. A small move slides, a move over the viewport
//!   rebuilds.
//! - `SetWindowed` turns the optimization on or off.
//! - `ShapeChanged` reports a new tile size, gap, wrap, row height, columns,
//!   or width.
//! - `Replaced` reports that the listing was replaced.
//! - `Renamed` reports that an entry was renamed.
//!
//! Events that carry geometry carry the same fields as `Follow` so the
//! adapter never recomputes a window itself.
//!
//! ## Invariants
//!
//! - `Empty` holds exactly while `total_rows` is zero. With rows, the toggle
//!   alone decides `Full` versus `Sliding`.
//! - `count <= total_rows` and `first + count <= total_rows`.
//! - `Follow` clamps `top` to `total_rows.saturating_sub(viewport_rows.max(1))`,
//!   so a zero-height viewport still names a real row.
//! - The window always covers the visible viewport after `Follow`. Grid rows
//!   can sit at a partial cell offset, which makes the viewport touch one extra
//!   row at the bottom; the two-row overscan covers it.
//! - A slide names two ordered, disjoint bands inside the new window that
//!   never overlap a kept row. The adapter unmounts everything outside the new
//!   window first, then mounts the bands, so occupancy never exceeds the new
//!   window and no band can overrun the slot pool.
//! - Sliding never exceeds the pool. A move over the viewport rebuilds.
//! - All other events rebuild, because the cached descriptors no longer match.
//! - The state is the single source of the mounted index range. Occupancy
//!   after applying any effect equals [`RowWindow::rows`].

use std::ops::Range;

/// Extra rows mounted on each side of the viewport.
pub(crate) const OVERSCAN_ROWS: u32 = 2;

/// The mounted-row window for one file view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowWindow {
    /// Zero rows, with the windowing toggle remembered.
    Empty { windowed: bool },
    /// Windowing off. Every row is mounted.
    Full { total: u32 },
    /// Windowing on. Only `first..first + count` is mounted.
    Sliding { first: u32, count: u32 },
}

/// What the adapter must do to reach the window a command names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowEffect {
    /// The mounted range is already correct.
    Unchanged,
    /// Keep the overlap, unmount outside the new window, then mount the bands.
    Slide { entered_top: Range<u32>, entered_bottom: Range<u32> },
    /// Unmount everything and mount the new window from scratch.
    Rebuild,
}

impl RowWindow {
    /// Start empty with a windowing toggle.
    #[must_use]
    pub(crate) fn new(windowed: bool) -> Self {
        Self::Empty { windowed }
    }

    /// Follow a scroll move.
    pub(crate) fn follow(&mut self, top: u32, viewport_rows: u32, total_rows: u32) -> WindowEffect {
        let viewport_rows = viewport_rows.max(1);
        if total_rows == 0 {
            let was_empty = matches!(self, Self::Empty { .. });
            *self = Self::Empty { windowed: self.windowed() };
            return if was_empty { WindowEffect::Unchanged } else { WindowEffect::Rebuild };
        }
        match *self {
            Self::Full { .. } => {
                *self = Self::Full { total: total_rows };
                WindowEffect::Unchanged
            }
            Self::Empty { windowed } => {
                if windowed {
                    let range = window_range(top, viewport_rows, total_rows);
                    *self = Self::sliding(range);
                } else {
                    *self = Self::Full { total: total_rows };
                }
                WindowEffect::Rebuild
            }
            Self::Sliding { first, count } => {
                let old = first..first.saturating_add(count);
                let range = window_range(top, viewport_rows, total_rows);
                if range == old {
                    *self = Self::sliding(range);
                    return WindowEffect::Unchanged;
                }
                let old_top = first.saturating_add(OVERSCAN_ROWS);
                let new_top = range.start.saturating_add(OVERSCAN_ROWS);
                let effect = if old_top.abs_diff(new_top) > viewport_rows {
                    WindowEffect::Rebuild
                } else {
                    WindowEffect::Slide {
                        entered_top: entered_top(&old, &range),
                        entered_bottom: entered_bottom(&old, &range),
                    }
                };
                *self = Self::sliding(range);
                effect
            }
        }
    }

    /// Turn the windowing optimization on or off.
    pub(crate) fn set_windowed(
        &mut self,
        windowed: bool,
        top: u32,
        viewport_rows: u32,
        total_rows: u32,
    ) -> WindowEffect {
        let viewport_rows = viewport_rows.max(1);
        if total_rows == 0 {
            let was_windowed = self.windowed();
            *self = Self::Empty { windowed };
            return if was_windowed == windowed { WindowEffect::Unchanged } else { WindowEffect::Rebuild };
        }
        match *self {
            Self::Full { .. } if !windowed => {
                *self = Self::Full { total: total_rows };
                WindowEffect::Unchanged
            }
            Self::Sliding { first, count } if windowed => {
                let old = first..first.saturating_add(count);
                let range = window_range(top, viewport_rows, total_rows);
                *self = Self::sliding(range.clone());
                if range == old { WindowEffect::Unchanged } else { WindowEffect::Rebuild }
            }
            _ if windowed => {
                *self = Self::sliding(window_range(top, viewport_rows, total_rows));
                WindowEffect::Rebuild
            }
            _ => {
                *self = Self::Full { total: total_rows };
                WindowEffect::Rebuild
            }
        }
    }

    /// Rebuild after the layout shape changed.
    pub(crate) fn shape_changed(&mut self, top: u32, viewport_rows: u32, total_rows: u32) -> WindowEffect {
        self.rebuild(top, viewport_rows, total_rows)
    }

    /// Rebuild after the listing was replaced.
    pub(crate) fn replaced(&mut self, top: u32, viewport_rows: u32, total_rows: u32) -> WindowEffect {
        self.rebuild(top, viewport_rows, total_rows)
    }

    /// Rebuild after an entry was renamed.
    #[allow(dead_code, reason = "inline rename lands later")]
    pub(crate) fn renamed(&mut self, top: u32, viewport_rows: u32, total_rows: u32) -> WindowEffect {
        self.rebuild(top, viewport_rows, total_rows)
    }

    /// The full mount range, or `None` for an empty listing.
    #[must_use]
    pub(crate) fn rows(&self) -> Option<Range<u32>> {
        match *self {
            Self::Empty { .. } => None,
            Self::Full { total } => Some(0..total),
            Self::Sliding { first, count } => Some(first..first.saturating_add(count)),
        }
    }

    /// Whether windowing is on. `Full` answers false and `Empty` keeps its bit.
    #[must_use]
    pub(crate) fn windowed(&self) -> bool {
        match *self {
            Self::Empty { windowed } => windowed,
            Self::Full { .. } => false,
            Self::Sliding { .. } => true,
        }
    }

    fn rebuild(&mut self, top: u32, viewport_rows: u32, total_rows: u32) -> WindowEffect {
        let viewport_rows = viewport_rows.max(1);
        if total_rows == 0 {
            *self = Self::Empty { windowed: self.windowed() };
            return WindowEffect::Rebuild;
        }
        if self.windowed() {
            *self = Self::sliding(window_range(top, viewport_rows, total_rows));
        } else {
            *self = Self::Full { total: total_rows };
        }
        WindowEffect::Rebuild
    }

    fn sliding(range: Range<u32>) -> Self {
        Self::Sliding { first: range.start, count: range.end.saturating_sub(range.start) }
    }
}

/// The clamped window for a scroll top.
fn window_range(top: u32, viewport_rows: u32, total_rows: u32) -> Range<u32> {
    let top = top.min(total_rows.saturating_sub(viewport_rows));
    let start = top.saturating_sub(OVERSCAN_ROWS);
    let end = top.saturating_add(viewport_rows).saturating_add(OVERSCAN_ROWS).min(total_rows);
    start..end
}

/// The rows entering above the old window, from the top edge up to the overlap.
fn entered_top(old: &Range<u32>, new: &Range<u32>) -> Range<u32> {
    if new.start < old.start { new.start..old.start.min(new.end) } else { 0..0 }
}

/// The rows entering below the old window, from the overlap to the bottom edge.
fn entered_bottom(old: &Range<u32>, new: &Range<u32>) -> Range<u32> {
    if new.end > old.end { old.end.max(new.start)..new.end } else { 0..0 }
}

#[cfg(test)]
mod tests {
    use super::{OVERSCAN_ROWS, RowWindow, WindowEffect};
    use std::collections::BTreeSet;

    /// A tiny deterministic linear congruential generator for the walk tests.
    struct Lcg(u32);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.0
        }
    }

    fn slide_effect(effect: &WindowEffect) -> (&std::ops::Range<u32>, &std::ops::Range<u32>) {
        match effect {
            WindowEffect::Slide { entered_top, entered_bottom } => (entered_top, entered_bottom),
            other => panic!("expected a slide, got {other:?}"),
        }
    }

    fn rows_of(window: &RowWindow) -> Vec<u32> {
        window.rows().expect("rows").collect()
    }

    #[test]
    fn small_delta_slides_and_keeps_overlap() {
        let mut window = RowWindow::new(true);
        assert_eq!(window.follow(100, 10, 1_000), WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (98..112).collect::<Vec<_>>());

        let effect = window.follow(103, 10, 1_000);
        let (top, bottom) = slide_effect(&effect);
        assert_eq!((top.start, top.end), (0, 0));
        assert_eq!((bottom.start, bottom.end), (112, 115));
        let rows = rows_of(&window);
        assert_eq!(rows, (101..115).collect::<Vec<_>>());
        assert!(rows.contains(&101) && rows.contains(&111), "the overlap stays mounted");
        assert!(!rows.contains(&98), "the rows that left are gone");
    }

    #[test]
    fn delta_at_the_viewport_still_slides() {
        let mut window = RowWindow::new(true);
        window.follow(100, 10, 1_000);
        let effect = window.follow(110, 10, 1_000);
        let (top, bottom) = slide_effect(&effect);
        assert_eq!((top.start, top.end), (0, 0));
        assert_eq!((bottom.start, bottom.end), (112, 122));
        assert_eq!(rows_of(&window), (108..122).collect::<Vec<_>>());
    }

    #[test]
    fn delta_over_the_viewport_rebuilds() {
        let mut window = RowWindow::new(true);
        window.follow(100, 10, 1_000);
        assert_eq!(window.follow(111, 10, 1_000), WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (109..123).collect::<Vec<_>>());
    }

    #[test]
    fn full_mounts_every_row_and_ignores_follows() {
        let mut window = RowWindow::new(false);
        assert_eq!(window.follow(25, 10, 100), WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (0..100).collect::<Vec<_>>());
        assert_eq!(window.follow(0, 10, 100), WindowEffect::Unchanged);
        assert_eq!(window.follow(10_000, 10, 100), WindowEffect::Unchanged);
        assert_eq!(rows_of(&window), (0..100).collect::<Vec<_>>());

        assert_eq!(window.set_windowed(true, 40, 10, 100), WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (38..52).collect::<Vec<_>>());

        assert_eq!(window.set_windowed(false, 40, 10, 100), WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (0..100).collect::<Vec<_>>());
    }

    #[test]
    fn window_is_clamped_at_both_ends() {
        let mut window = RowWindow::new(true);
        window.follow(0, 10, 100);
        assert_eq!(rows_of(&window), (0..12).collect::<Vec<_>>());

        let effect = window.follow(500, 10, 100);
        assert_eq!(effect, WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (88..100).collect::<Vec<_>>());

        window.follow(500, 200, 100);
        assert_eq!(rows_of(&window), (0..100).collect::<Vec<_>>());

        window.follow(0, 10, 3);
        assert_eq!(rows_of(&window), (0..3).collect::<Vec<_>>());
    }

    #[test]
    fn overscan_is_two_rows_each_side_and_clipped() {
        let mut window = RowWindow::new(true);
        window.follow(50, 10, 1_000);
        let rows = window.rows().expect("rows");
        assert_eq!(rows, (50 - OVERSCAN_ROWS)..(50 + 10 + OVERSCAN_ROWS));
        assert_eq!(OVERSCAN_ROWS, 2);

        window.follow(0, 10, 1_000);
        assert_eq!(window.rows(), Some(0..12));
        window.follow(990, 10, 1_000);
        assert_eq!(window.rows(), Some(988..1_000));
    }

    #[test]
    fn random_walk_keeps_the_window_unique_and_ordered() {
        for columns in [4, 1] {
            let viewport_rows = 6;
            let total_rows = 300;
            let pool = usize::try_from((viewport_rows + OVERSCAN_ROWS * 2) * columns).expect("pool fits");
            let mut window = RowWindow::new(true);
            let mut mounted = BTreeSet::new();
            let mut rng = Lcg(0x5eed);
            window.follow(0, viewport_rows, total_rows);
            mounted.extend(window.rows().expect("rows"));

            for _ in 0..400 {
                let step = i64::from(rng.next() % 16) - 5;
                let top = u32::try_from((i64::from(rng.next() % total_rows) + step).clamp(0, i64::from(total_rows)))
                    .expect("in range");
                let before = mounted.clone();
                let effect = window.follow(top, viewport_rows, total_rows);
                let new_rows = window.rows().expect("rows");
                let new_set: BTreeSet<u32> = new_rows.clone().collect();
                mounted.retain(|index| new_set.contains(index));

                let bands = match &effect {
                    WindowEffect::Slide { entered_top, entered_bottom } => {
                        assert!(
                            entered_bottom.is_empty() || entered_top.end <= entered_bottom.start,
                            "bands are ordered: {entered_top:?} then {entered_bottom:?} in {new_rows:?} from {before:?}"
                        );
                        let mut total = 0usize;
                        for band in [entered_top, entered_bottom] {
                            total += band.len();
                            if !band.is_empty() {
                                assert!(band.start >= new_rows.start && band.end <= new_rows.end);
                            }
                            for index in band.clone() {
                                assert!(!before.contains(&index), "a band names no kept row");
                                assert!(mounted.insert(index), "a band names no duplicate");
                            }
                        }
                        assert!(total <= pool);
                        total
                    }
                    WindowEffect::Rebuild => {
                        mounted.clear();
                        mounted.extend(new_rows.clone());
                        new_rows.len()
                    }
                    WindowEffect::Unchanged => 0,
                };
                assert!(bands <= pool);

                assert_eq!(mounted, new_set, "occupancy equals rows()");
                let state = match window {
                    RowWindow::Sliding { first, count } => (first, count),
                    other => panic!("expected a sliding window, got {other:?}"),
                };
                assert!(state.1 <= total_rows);
                assert!(state.0 + state.1 <= total_rows);
            }
        }
    }

    #[test]
    fn shape_rename_replaced_and_length_drop_rebuild() {
        let mut window = RowWindow::new(true);
        window.follow(50, 5, 100);
        assert_eq!(window.shape_changed(50, 5, 100), WindowEffect::Rebuild);
        assert_eq!(window.renamed(50, 5, 100), WindowEffect::Rebuild);
        assert_eq!(window.replaced(50, 5, 100), WindowEffect::Rebuild);
        assert_eq!(window.follow(50, 5, 20), WindowEffect::Rebuild);
        assert_eq!(rows_of(&window), (13..20).collect::<Vec<_>>());

        assert_eq!(window.follow(0, 5, 0), WindowEffect::Rebuild);
        assert!(window.rows().is_none());

        let mut zero_height = RowWindow::new(true);
        assert_eq!(zero_height.follow(5, 0, 100), WindowEffect::Rebuild);
        let rows = zero_height.rows().expect("rows");
        assert!(rows.contains(&5), "a zero-height viewport still names a real row");
    }

    #[test]
    fn empty_keeps_the_toggle() {
        let mut off = RowWindow::new(false);
        off.follow(0, 10, 0);
        assert!(!off.windowed());
        assert_eq!(off.follow(0, 10, 5), WindowEffect::Rebuild);
        assert_eq!(off.rows(), Some(0..5));
        assert_eq!(off, RowWindow::Full { total: 5 });

        let mut on = RowWindow::new(true);
        on.follow(0, 10, 0);
        assert!(on.windowed());
        assert_eq!(on.follow(0, 10, 5), WindowEffect::Rebuild);
        assert_eq!(on.rows(), Some(0..5));
        assert!(matches!(on, RowWindow::Sliding { .. }));

        assert_eq!(on.set_windowed(false, 0, 10, 0), WindowEffect::Rebuild);
        assert!(!on.windowed());
    }

    #[test]
    fn bands_are_empty_when_the_window_does_not_move() {
        let mut window = RowWindow::new(true);
        window.follow(0, 10, 50);
        let effect = window.follow(0, 10, 50);
        assert_eq!(effect, WindowEffect::Unchanged);
        assert_eq!(rows_of(&window), (0..12).collect::<Vec<_>>());

        window.follow(10_000, 10, 50);
        let effect = window.follow(20_000, 10, 50);
        assert_eq!(effect, WindowEffect::Unchanged);
        let (top, bottom) = match effect {
            WindowEffect::Unchanged => (0..0, 0..0),
            _ => unreachable!(),
        };
        assert!(top.is_empty() && bottom.is_empty());
    }

    #[test]
    fn set_windowed_to_the_same_value_is_unchanged() {
        let mut window = RowWindow::new(true);
        window.follow(25, 10, 100);
        assert_eq!(window.set_windowed(true, 25, 10, 100), WindowEffect::Unchanged);
        assert_eq!(window.set_windowed(false, 25, 10, 100), WindowEffect::Rebuild);
        assert_eq!(window.set_windowed(false, 25, 10, 100), WindowEffect::Unchanged);
    }
}
