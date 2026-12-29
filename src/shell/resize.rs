//! Mouse-resizable shell region edges.
//!
//! ## States
//!
//! [`ResizeGesture`] owns one drag: `Idle`, `Pressed { edge, grab, start }`, or
//! `Dragging { edge, grab, start, applied }`. `grab` is the pointer cell at the
//! press, `start` is the press-time region size, and `applied` is the last size
//! sent to the shell.
//!
//! ## Events
//!
//! `Press { edge, cell, start }` arms one edge, `Move { cell, limits }` and
//! `Release { cell, limits }` carry the pointer cell on the edge axis, and
//! `Cancel` restores the press-time size.
//!
//! ## Effects
//!
//! `Apply { edge, size }` is the live step and the cancel restore. `Commit
//! { edge, size, from }` is the release, and `from` tells the runtime whether
//! the visibility changed during the gesture.
//!
//! ## Invariants
//!
//! - One gesture owns one edge; the edge never changes until the machine is idle.
//! - A press always re-arms, from any state, so a lost button release cannot
//!   wedge the machine. The previous size stays applied and is not committed by
//!   the new press.
//! - A move computes `base + (cell - grab) * sign`, where `base` is
//!   `start.size()` and `Hidden` counts as zero. The size is re-derived from the
//!   pointer on every event, so overshooting a limit needs no unwind.
//! - Collapse has hysteresis. While shown, the region collapses when the request
//!   is at most `min - RESIZE_COLLAPSE_SNAP`. While hidden, it comes back when
//!   the request reaches `min`.
//! - A shown size is clamped to the limits. A hidden one stays hidden below the
//!   minimum.
//! - `applied` suppresses an effect when the size did not change.
//! - Once `Dragging`, the machine never returns to `Pressed` before going idle.
//! - A press with no movement commits nothing.
//! - `Release` in `Dragging` commits only when the final size differs from
//!   `start`; a final size equal to `start` is re-applied when `applied` drifted.
//! - `Cancel` in `Dragging` applies exactly `start`; in `Pressed` it does nothing.
//! - `Move` and `Release` in `Idle` are ignored.

use crate::config::writer::ConfigChange;

/// How far past the minimum a shown region must be dragged before it collapses.
pub(crate) const RESIZE_COLLAPSE_SNAP: u16 = 3;

/// The axis a resize edge measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeAxis {
    /// The edge moves along columns.
    Horizontal,
    /// The edge moves along rows.
    Vertical,
}

/// One draggable region edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeEdge {
    /// The right edge of the sidebar, which grows with a rightward drag.
    Sidebar,
    /// The left edge of the preview, which grows with a leftward drag.
    Preview,
    /// The top edge of the terminal drawer, which grows with an upward drag.
    Terminal,
}

impl ResizeEdge {
    /// The axis this edge moves along.
    pub(crate) const fn axis(self) -> ResizeAxis {
        match self {
            Self::Sidebar | Self::Preview => ResizeAxis::Horizontal,
            Self::Terminal => ResizeAxis::Vertical,
        }
    }

    /// The direction a positive pointer delta grows the region.
    pub(crate) const fn sign(self) -> i32 {
        match self {
            Self::Sidebar => 1,
            Self::Preview | Self::Terminal => -1,
        }
    }

    /// The pointer coordinate on this edge's axis.
    pub(crate) const fn cell(self, column: u16, row: u16) -> u16 {
        match self.axis() {
            ResizeAxis::Horizontal => column,
            ResizeAxis::Vertical => row,
        }
    }

    /// The config range this edge may take.
    pub(crate) const fn range(self) -> (u16, u16) {
        match self {
            Self::Sidebar => crate::config::SIDEBAR_WIDTH_RANGE,
            Self::Preview => crate::config::PREVIEW_WIDTH_RANGE,
            Self::Terminal => crate::config::TERMINAL_HEIGHT_RANGE,
        }
    }

    /// The human-readable edge name.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Sidebar => "Sidebar",
            Self::Preview => "Preview",
            Self::Terminal => "Terminal",
        }
    }

    /// The size change this edge persists.
    pub(crate) const fn size_change(self, size: u16) -> ConfigChange {
        match self {
            Self::Sidebar => ConfigChange::SidebarWidth(size),
            Self::Preview => ConfigChange::PreviewWidth(size),
            Self::Terminal => ConfigChange::TerminalHeight(size),
        }
    }

    /// The visibility change this edge persists, when its region has one.
    ///
    /// The terminal drawer's open state is not a setting, so it never has one.
    pub(crate) const fn visibility_change(self, shown: bool) -> Option<ConfigChange> {
        match self {
            Self::Sidebar => Some(ConfigChange::SidebarEnabled(shown)),
            Self::Preview => Some(ConfigChange::PreviewEnabled(shown)),
            Self::Terminal => None,
        }
    }
}

/// The size of one resizable region: shown at a width, or hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegionSize {
    /// The region is visible at this size.
    Shown(u16),
    /// The region is hidden and has no size for the drag math.
    Hidden,
}

impl RegionSize {
    /// The size in cells; a hidden region counts as zero.
    pub(crate) const fn size(self) -> u16 {
        match self {
            Self::Shown(size) => size,
            Self::Hidden => 0,
        }
    }

    /// Whether the region is visible.
    pub(crate) const fn is_shown(self) -> bool {
        matches!(self, Self::Shown(_))
    }

    /// The short state name.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Shown(_) => "shown",
            Self::Hidden => "hidden",
        }
    }
}

/// The sizes one drag may choose from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResizeLimits {
    min: u16,
    max: u16,
}

impl ResizeLimits {
    /// Build limits from a config range and the largest size the workspace allows.
    ///
    /// The maximum is never below the range minimum, so a tiny viewport still
    /// yields an ordered pair.
    pub(crate) const fn within(range: (u16, u16), available_max: u16) -> Self {
        let max = if range.1 < available_max { range.1 } else { available_max };
        Self { min: range.0, max: if max < range.0 { range.0 } else { max } }
    }

    /// The smallest allowed size.
    pub(crate) const fn min(self) -> u16 {
        self.min
    }

    /// The largest allowed size.
    pub(crate) const fn max(self) -> u16 {
        self.max
    }

    /// Clamp one size into the limits.
    pub(crate) const fn clamp(self, size: u16) -> u16 {
        if size < self.min {
            self.min
        } else if size > self.max() {
            self.max()
        } else {
            size
        }
    }
}

/// One input to the resize machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeEvent {
    /// A left press landed on one edge handle.
    Press {
        /// The pressed edge.
        edge: ResizeEdge,
        /// The pointer cell on the edge axis.
        cell: u16,
        /// The press-time region size.
        start: RegionSize,
    },
    /// The pointer moved while the edge holds the press.
    Move {
        /// The pointer cell on the edge axis.
        cell: u16,
        /// The sizes this drag may choose from.
        limits: ResizeLimits,
    },
    /// The left button came up.
    Release {
        /// The pointer cell on the edge axis.
        cell: u16,
        /// The sizes this drag may choose from.
        limits: ResizeLimits,
    },
    /// Escape, or another mode taking over.
    Cancel,
}

/// One effect the resize machine asks the runtime to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeEffect {
    /// Apply one size live, without persisting it.
    Apply {
        /// The affected edge.
        edge: ResizeEdge,
        /// The size to apply.
        size: RegionSize,
    },
    /// Apply the released size and persist what differs from the press.
    Commit {
        /// The affected edge.
        edge: ResizeEdge,
        /// The released size.
        size: RegionSize,
        /// The size at the press.
        from: RegionSize,
    },
}

/// The one owned resize machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ResizeGesture {
    /// No edge is pressed.
    #[default]
    Idle,
    /// An edge is pressed with no movement yet.
    Pressed {
        /// The pressed edge.
        edge: ResizeEdge,
        /// The pointer cell at the press.
        grab: u16,
        /// The press-time region size.
        start: RegionSize,
    },
    /// The pressed edge is following the pointer.
    Dragging {
        /// The pressed edge.
        edge: ResizeEdge,
        /// The pointer cell at the press.
        grab: u16,
        /// The press-time region size.
        start: RegionSize,
        /// The last size sent to the shell.
        applied: RegionSize,
    },
}

impl ResizeGesture {
    /// Whether a gesture owns the pointer.
    pub(crate) const fn is_live(self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// The edge the live gesture owns.
    pub(crate) const fn edge(self) -> Option<ResizeEdge> {
        match self {
            Self::Idle => None,
            Self::Pressed { edge, .. } | Self::Dragging { edge, .. } => Some(edge),
        }
    }

    /// The one transition owner.
    pub(crate) fn transition(&mut self, event: ResizeEvent) -> Option<ResizeEffect> {
        match event {
            ResizeEvent::Press { edge, cell, start } => {
                *self = Self::Pressed { edge, grab: cell, start };
                None
            }
            ResizeEvent::Move { cell, limits } => self.moved(cell, limits),
            ResizeEvent::Release { cell, limits } => self.released(cell, limits),
            ResizeEvent::Cancel => self.cancelled(),
        }
    }

    fn moved(&mut self, cell: u16, limits: ResizeLimits) -> Option<ResizeEffect> {
        match *self {
            Self::Idle => None,
            Self::Pressed { edge, grab, start } => {
                let size = resolve(edge, start, grab, cell, limits, start);
                *self = Self::Dragging { edge, grab, start, applied: size };
                (size != start).then_some(ResizeEffect::Apply { edge, size })
            }
            Self::Dragging { edge, grab, start, applied } => {
                let size = resolve(edge, start, grab, cell, limits, applied);
                if size == applied {
                    return None;
                }
                *self = Self::Dragging { edge, grab, start, applied: size };
                Some(ResizeEffect::Apply { edge, size })
            }
        }
    }

    fn released(&mut self, cell: u16, limits: ResizeLimits) -> Option<ResizeEffect> {
        match *self {
            Self::Idle => None,
            Self::Pressed { edge, grab, start } => {
                // A release can carry the final pointer cell without a Move in
                // between; derive the size from the release cell as well.
                let size = resolve(edge, start, grab, cell, limits, start);
                *self = Self::Idle;
                (size != start).then_some(ResizeEffect::Commit { edge, size, from: start })
            }
            Self::Dragging { edge, grab, start, applied } => {
                let size = resolve(edge, start, grab, cell, limits, applied);
                *self = Self::Idle;
                if size == start {
                    return (size != applied).then_some(ResizeEffect::Apply { edge, size });
                }
                Some(ResizeEffect::Commit { edge, size, from: start })
            }
        }
    }

    fn cancelled(&mut self) -> Option<ResizeEffect> {
        match *self {
            Self::Idle | Self::Pressed { .. } => {
                *self = Self::Idle;
                None
            }
            Self::Dragging { edge, start, .. } => {
                *self = Self::Idle;
                Some(ResizeEffect::Apply { edge, size: start })
            }
        }
    }
}

/// Resolve one pointer cell into the region size it asks for.
///
/// `current` is the last applied size, so the collapse hysteresis follows what
/// the user sees, while the raw request is always re-derived from `start`.
fn resolve(
    edge: ResizeEdge,
    start: RegionSize,
    grab: u16,
    cell: u16,
    limits: ResizeLimits,
    current: RegionSize,
) -> RegionSize {
    let delta = i32::from(cell).saturating_sub(i32::from(grab));
    let signed = delta.saturating_mul(edge.sign());
    let raw = i32::from(start.size()).saturating_add(signed).max(0);
    let raw = u16::try_from(raw).unwrap_or(u16::MAX);
    if current.is_shown() {
        if raw <= limits.min().saturating_sub(RESIZE_COLLAPSE_SNAP) {
            RegionSize::Hidden
        } else {
            RegionSize::Shown(limits.clamp(raw))
        }
    } else if raw >= limits.min() {
        RegionSize::Shown(limits.clamp(raw))
    } else {
        RegionSize::Hidden
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RESIZE_COLLAPSE_SNAP, RegionSize, ResizeAxis, ResizeEdge, ResizeEffect, ResizeEvent, ResizeGesture,
        ResizeLimits,
    };
    use crate::config::writer::ConfigChange;

    fn limits(edge: ResizeEdge) -> ResizeLimits {
        ResizeLimits::within(edge.range(), u16::MAX)
    }

    fn press(gesture: &mut ResizeGesture, edge: ResizeEdge, cell: u16, start: RegionSize) {
        assert_eq!(gesture.transition(ResizeEvent::Press { edge, cell, start }), None);
    }

    fn moved(gesture: &mut ResizeGesture, cell: u16, edge: ResizeEdge) -> Option<ResizeEffect> {
        gesture.transition(ResizeEvent::Move { cell, limits: limits(edge) })
    }

    #[test]
    fn each_edge_maps_to_its_axis_sign_range_and_change() {
        assert_eq!(ResizeEdge::Sidebar.axis(), ResizeAxis::Horizontal);
        assert_eq!(ResizeEdge::Preview.axis(), ResizeAxis::Horizontal);
        assert_eq!(ResizeEdge::Terminal.axis(), ResizeAxis::Vertical);
        assert_eq!(ResizeEdge::Sidebar.sign(), 1);
        assert_eq!(ResizeEdge::Preview.sign(), -1);
        assert_eq!(ResizeEdge::Terminal.sign(), -1);
        assert_eq!(ResizeEdge::Sidebar.range(), crate::config::SIDEBAR_WIDTH_RANGE);
        assert_eq!(ResizeEdge::Preview.range(), crate::config::PREVIEW_WIDTH_RANGE);
        assert_eq!(ResizeEdge::Terminal.range(), crate::config::TERMINAL_HEIGHT_RANGE);
        assert_eq!(ResizeEdge::Sidebar.size_change(30), ConfigChange::SidebarWidth(30));
        assert_eq!(ResizeEdge::Preview.size_change(30), ConfigChange::PreviewWidth(30));
        assert_eq!(ResizeEdge::Terminal.size_change(30), ConfigChange::TerminalHeight(30));
        assert_eq!(ResizeEdge::Sidebar.visibility_change(false), Some(ConfigChange::SidebarEnabled(false)));
        assert_eq!(ResizeEdge::Preview.visibility_change(true), Some(ConfigChange::PreviewEnabled(true)));
        assert_eq!(ResizeEdge::Terminal.visibility_change(false), None, "the drawer is not a setting");
        assert_eq!(ResizeEdge::Sidebar.cell(7, 3), 7);
        assert_eq!(ResizeEdge::Terminal.cell(7, 3), 3);
    }

    #[test]
    fn a_rightward_drag_grows_the_sidebar_by_the_delta() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        assert_eq!(
            moved(&mut gesture, 15, ResizeEdge::Sidebar),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Sidebar, size: RegionSize::Shown(29) })
        );
        assert!(gesture.is_live());
        assert_eq!(gesture.edge(), Some(ResizeEdge::Sidebar));
    }

    #[test]
    fn a_leftward_preview_drag_and_an_upward_terminal_drag_grow() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Preview, 100, RegionSize::Shown(40));
        assert_eq!(
            moved(&mut gesture, 95, ResizeEdge::Preview),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Preview, size: RegionSize::Shown(45) })
        );
        press(&mut gesture, ResizeEdge::Terminal, 20, RegionSize::Shown(12));
        assert_eq!(
            moved(&mut gesture, 17, ResizeEdge::Terminal),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Terminal, size: RegionSize::Shown(15) })
        );
    }

    #[test]
    fn a_shown_size_clamps_at_the_maximum() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 0, RegionSize::Shown(24));
        let capped = ResizeLimits::within(ResizeEdge::Sidebar.range(), 30);
        assert_eq!(
            gesture.transition(ResizeEvent::Move { cell: 40, limits: capped }),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Sidebar, size: RegionSize::Shown(30) })
        );
        assert_eq!(
            gesture.transition(ResizeEvent::Move { cell: 60, limits: capped }),
            None,
            "the clamped size suppresses a repeat"
        );
    }

    #[test]
    fn dragging_to_the_snap_threshold_hides_the_region() {
        let mut gesture = ResizeGesture::default();
        let edge = ResizeEdge::Sidebar;
        let min = edge.range().0;
        press(&mut gesture, edge, 40, RegionSize::Shown(min.saturating_add(10)));
        let target = min.saturating_sub(RESIZE_COLLAPSE_SNAP);
        assert_eq!(
            moved(&mut gesture, 40u16.saturating_sub(10 + RESIZE_COLLAPSE_SNAP), edge),
            Some(ResizeEffect::Apply { edge, size: RegionSize::Hidden }),
            "the request at {target} is at the snap threshold"
        );
    }

    #[test]
    fn one_more_cell_inward_while_hidden_does_nothing() {
        let mut gesture = ResizeGesture::default();
        let edge = ResizeEdge::Sidebar;
        let min = edge.range().0;
        press(&mut gesture, edge, 40, RegionSize::Shown(min.saturating_add(10)));
        let _ = moved(&mut gesture, 40u16.saturating_sub(10 + RESIZE_COLLAPSE_SNAP), edge);
        assert_eq!(moved(&mut gesture, 0, edge), None, "a hidden region stays hidden below the minimum");
    }

    #[test]
    fn dragging_out_from_hidden_comes_back_at_the_minimum() {
        let mut gesture = ResizeGesture::default();
        let edge = ResizeEdge::Sidebar;
        let min = edge.range().0;
        press(&mut gesture, edge, 0, RegionSize::Hidden);
        assert_eq!(moved(&mut gesture, min.saturating_sub(1), edge), None, "below the minimum stays hidden");
        assert_eq!(
            moved(&mut gesture, min, edge),
            Some(ResizeEffect::Apply { edge, size: RegionSize::Shown(min) }),
            "the minimum reopens the region"
        );
    }

    #[test]
    fn a_move_along_the_other_axis_changes_nothing() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        // The caller resolves the cell on the edge axis; the same column is the
        // same request, so a vertical move cannot change a horizontal edge.
        assert_eq!(moved(&mut gesture, 10, ResizeEdge::Sidebar), None);
    }

    #[test]
    fn press_then_release_commits_nothing() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        assert_eq!(gesture.transition(ResizeEvent::Release { cell: 10, limits: limits(ResizeEdge::Sidebar) }), None);
        assert!(!gesture.is_live());
    }

    #[test]
    fn cancel_after_moving_applies_the_press_time_size() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        let _ = moved(&mut gesture, 15, ResizeEdge::Sidebar);
        assert_eq!(
            gesture.transition(ResizeEvent::Cancel),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Sidebar, size: RegionSize::Shown(24) })
        );
        assert!(!gesture.is_live());
    }

    #[test]
    fn cancel_after_collapsing_applies_the_press_time_shown_size() {
        let mut gesture = ResizeGesture::default();
        let edge = ResizeEdge::Sidebar;
        press(&mut gesture, edge, 40, RegionSize::Shown(24));
        let _ = moved(&mut gesture, 0, edge);
        assert_eq!(
            gesture.transition(ResizeEvent::Cancel),
            Some(ResizeEffect::Apply { edge, size: RegionSize::Shown(24) })
        );
    }

    #[test]
    fn cancel_in_pressed_does_nothing() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Preview, 10, RegionSize::Shown(40));
        assert_eq!(gesture.transition(ResizeEvent::Cancel), None);
        assert!(!gesture.is_live());
    }

    #[test]
    fn a_second_press_while_dragging_rearms_with_the_new_start() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        let _ = moved(&mut gesture, 14, ResizeEdge::Sidebar);
        press(&mut gesture, ResizeEdge::Preview, 80, RegionSize::Shown(30));
        assert_eq!(gesture.edge(), Some(ResizeEdge::Preview), "the new press owns the gesture");
        assert_eq!(
            moved(&mut gesture, 75, ResizeEdge::Preview),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Preview, size: RegionSize::Shown(35) }),
            "the delta is measured from the new press, not the old applied size"
        );
    }

    #[test]
    fn idle_ignores_move_and_release() {
        let mut gesture = ResizeGesture::default();
        assert_eq!(moved(&mut gesture, 10, ResizeEdge::Sidebar), None);
        assert_eq!(gesture.transition(ResizeEvent::Release { cell: 10, limits: limits(ResizeEdge::Sidebar) }), None);
    }

    #[test]
    fn release_after_a_drag_commits_the_final_size() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        let _ = moved(&mut gesture, 15, ResizeEdge::Sidebar);
        assert_eq!(
            gesture.transition(ResizeEvent::Release { cell: 18, limits: limits(ResizeEdge::Sidebar) }),
            Some(ResizeEffect::Commit {
                edge: ResizeEdge::Sidebar,
                size: RegionSize::Shown(32),
                from: RegionSize::Shown(24),
            })
        );
    }

    #[test]
    fn a_release_back_at_the_start_reapplies_when_the_size_drifted() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        let _ = moved(&mut gesture, 20, ResizeEdge::Sidebar);
        assert_eq!(
            gesture.transition(ResizeEvent::Release { cell: 10, limits: limits(ResizeEdge::Sidebar) }),
            Some(ResizeEffect::Apply { edge: ResizeEdge::Sidebar, size: RegionSize::Shown(24) }),
            "the shell returns to the press size instead of staying at the last applied one"
        );
    }

    #[test]
    fn limits_never_order_the_max_below_the_min() {
        let limits = ResizeLimits::within((12, 48), 0);
        assert_eq!(limits.min(), 12);
        assert_eq!(limits.max(), 12);
        assert_eq!(limits.clamp(0), 12);
        assert_eq!(limits.clamp(99), 12);
    }
    #[test]
    fn a_press_released_at_a_new_cell_without_a_move_commits_the_release_coordinate() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Sidebar, 10, RegionSize::Shown(24));
        assert_eq!(
            gesture.transition(ResizeEvent::Release { cell: 16, limits: limits(ResizeEdge::Sidebar) }),
            Some(ResizeEffect::Commit {
                edge: ResizeEdge::Sidebar,
                size: RegionSize::Shown(30),
                from: RegionSize::Shown(24),
            })
        );
        assert!(!gesture.is_live());
    }

    #[test]
    fn a_press_released_at_the_press_cell_still_commits_nothing() {
        let mut gesture = ResizeGesture::default();
        press(&mut gesture, ResizeEdge::Preview, 40, RegionSize::Shown(30));
        assert_eq!(gesture.transition(ResizeEvent::Release { cell: 40, limits: limits(ResizeEdge::Preview) }), None);
        assert!(!gesture.is_live());
    }
}
