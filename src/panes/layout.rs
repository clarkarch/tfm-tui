//! The pane layout: one pane, or a split with one active side.
//!
//! This is a leaf domain module: it owns no browser, no widget, and no
//! filesystem. It answers *which pane is visible and which owns the keyboard*,
//! and reports the data changes a caller must make to the panes themselves.
//!
//! ## States
//!
//! - [`PaneLayout::Single`]: one pane. It has no active side to get out of
//!   range; every query resolves to [`PaneSide::First`].
//! - [`PaneLayout::Split { active }`]: two panes, one of them active.
//!
//! [`PaneLayoutState`] wraps that enum with two orthogonal facts: whether the
//! second pane was ever shown (so a first enable seeds it and later ones
//! remember it), and whether the viewport is wide enough to paint both panes.
//!
//! ## Events
//!
//! - `Toggle`: show the second pane, or hide it.
//! - `Activate(side)`: give the keyboard to a side of an existing split.
//! - `Viewport { wide_enough }`: the terminal crossed the split breakpoint.
//! - `Restore { split, active }`: adopt a saved session layout.
//! - `Remember`: a restored second-pane record exists, so a later enable must
//!   not reseed it.
//!
//! ## Effects
//!
//! - `None`: nothing changed.
//! - `Changed`: the layout changed and the caller must resync.
//! - `SeedSecond`: the split just appeared for the first time; copy the active
//!   pane into the second one with a fresh history.
//! - `SwapForSingle`: the split is gone while the second pane was active; swap
//!   the two pane states first so the visible pane is the one that had focus.
//! - `FocusRepaired`: the viewport narrowed while the second pane was active;
//!   focus must repair to the first pane. The stored active side is kept.
//!
//! ## Invariants
//!
//! 1. `Single` exposes no active side and always resolves to the first pane.
//! 2. `Split` always names one valid active side.
//! 3. Toggle from `Single` to `Split` seeds the second pane only when presence
//!    is `NeverShown`, then marks it remembered. A split constructed directly
//!    is already remembered.
//! 4. A request that does not change the variant is a no-op (`None`).
//! 5. Toggle from `Split` to `Single` requests a swap exactly when the second
//!    pane is the resolved active one: a pane hidden by a narrow viewport never
//!    swaps the pane the user is looking at.
//! 6. When the viewport is too narrow, the resolved active pane is the first
//!    while the stored active side is kept for when the split returns.
//! 7. `Activate` is a no-op while the split is hidden, for either side: it
//!    never overwrites the stored side.
//! 8. Restore forces the first pane when `split` is false.

/// One side of the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PaneSide {
    /// The left pane, the only pane in single mode.
    #[default]
    First,
    /// The right pane of a split.
    Second,
}

impl PaneSide {
    /// The other side.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }

    /// The pane slot index.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::First => 0,
            Self::Second => 1,
        }
    }
}

/// The fact the focus cycle reads: whether both panes are visible and which
/// side owns the keyboard. It is passed into one transition and never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PaneStops {
    split: bool,
    active: PaneSide,
}

impl PaneStops {
    /// The stops for one layout moment.
    #[must_use]
    pub const fn new(split: bool, active: PaneSide) -> Self {
        Self { split, active }
    }

    /// Whether the second pane is a focus stop.
    #[must_use]
    pub const fn split(self) -> bool {
        self.split
    }

    /// The side that currently owns the keyboard.
    #[must_use]
    pub const fn active(self) -> PaneSide {
        self.active
    }
}

/// The stored shape of the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaneLayout {
    /// One pane, always the first.
    #[default]
    Single,
    /// Two panes with one active side.
    Split {
        /// The side that owns the keyboard.
        active: PaneSide,
    },
}

impl PaneLayout {
    /// Whether two panes are stored.
    #[must_use]
    pub const fn is_split(self) -> bool {
        matches!(self, Self::Split { .. })
    }

    /// The stored active side. `Single` resolves to the first pane.
    #[must_use]
    pub const fn active(self) -> PaneSide {
        match self {
            Self::Single => PaneSide::First,
            Self::Split { active } => active,
        }
    }
}

/// Whether the second pane was ever shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PanePresence {
    /// Never shown: the next enable seeds it from the active pane.
    #[default]
    NeverShown,
    /// Shown before: the next enable keeps wherever the user left it.
    Remembered,
}

/// One layout event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutEvent {
    /// Show the second pane, or hide it.
    Toggle,
    /// Give the keyboard to one side of an existing split.
    Activate(PaneSide),
    /// The width available for file panes crossed the breakpoint.
    Viewport {
        /// Whether both panes fit at the minimum width.
        wide_enough: bool,
    },
    /// Adopt a stored layout shape in one step.
    ///
    /// The session restore path uses this when the split is hidden: `Activate`
    /// is a no-op there, so the stored active side is recorded directly and a
    /// later widening returns to it.
    Restore {
        /// Whether the stored layout is a split.
        split: bool,
        /// The stored active side; ignored when not split.
        active: PaneSide,
    },
    /// A restored second-pane record exists.
    Remember,
}

/// What one transition asks the caller to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutEffect {
    /// Nothing changed.
    None,
    /// The layout changed; resync views and focus.
    Changed,
    /// The split appeared for the first time: seed the second pane.
    SeedSecond,
    /// The split closed while the second pane was active: swap the panes.
    SwapForSingle,
    /// The viewport narrowed while the second pane was active.
    FocusRepaired,
}

/// The layout plus its memory of the second pane and the viewport fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneLayoutState {
    layout: PaneLayout,
    presence: PanePresence,
    wide_enough: bool,
}

impl Default for PaneLayoutState {
    fn default() -> Self {
        Self::new(PaneLayout::Single)
    }
}

impl PaneLayoutState {
    /// A split-capable layout at one starting shape. The viewport starts wide
    /// enough; the first resize event corrects it.
    ///
    /// A split always starts remembered: the second pane is already part of
    /// the stored shape, so a later toggle must not reseed it.
    #[must_use]
    pub const fn new(layout: PaneLayout) -> Self {
        let presence = if layout.is_split() { PanePresence::Remembered } else { PanePresence::NeverShown };
        Self { layout, presence, wide_enough: true }
    }

    /// The stored layout.
    #[must_use]
    pub const fn layout(&self) -> PaneLayout {
        self.layout
    }

    /// Whether the stored layout is a split.
    #[must_use]
    pub const fn is_split(&self) -> bool {
        self.layout.is_split()
    }

    /// The stored active side, independent of the viewport.
    #[must_use]
    pub const fn stored_active(&self) -> PaneSide {
        self.layout.active()
    }

    /// The side that actually owns the keyboard: the first pane while the
    /// second is hidden, otherwise the stored active side.
    #[must_use]
    pub const fn resolved_active(&self) -> PaneSide {
        if self.split_visible() { self.layout.active() } else { PaneSide::First }
    }

    /// Whether two panes are stored *and* the viewport fits both.
    #[must_use]
    pub const fn split_visible(&self) -> bool {
        self.layout.is_split() && self.wide_enough
    }

    /// Whether the second pane was ever shown.
    #[must_use]
    pub const fn second_remembered(&self) -> bool {
        matches!(self.presence, PanePresence::Remembered)
    }

    /// The fact focus stops read: whether both panes are visible and which
    /// side owns the keyboard.
    #[must_use]
    pub const fn stops(&self) -> PaneStops {
        PaneStops::new(self.split_visible(), self.resolved_active())
    }

    /// Apply one event.
    pub fn transition(&mut self, event: LayoutEvent) -> LayoutEffect {
        match event {
            LayoutEvent::Toggle => self.toggle(),
            LayoutEvent::Activate(side) => self.activate(side),
            LayoutEvent::Viewport { wide_enough } => self.viewport(wide_enough),
            LayoutEvent::Restore { split, active } => self.restore(split, active),
            LayoutEvent::Remember => {
                self.presence = PanePresence::Remembered;
                LayoutEffect::None
            }
        }
    }

    fn toggle(&mut self) -> LayoutEffect {
        match self.layout {
            PaneLayout::Single => {
                self.layout = PaneLayout::Split { active: PaneSide::First };
                match self.presence {
                    PanePresence::NeverShown => {
                        self.presence = PanePresence::Remembered;
                        LayoutEffect::SeedSecond
                    }
                    PanePresence::Remembered => LayoutEffect::Changed,
                }
            }
            PaneLayout::Split { .. } => {
                // Only a pane the user can actually see may swap: with a narrow
                // viewport the second pane is hidden and the first is on screen.
                let swap = self.resolved_active() == PaneSide::Second;
                self.layout = PaneLayout::Single;
                if swap { LayoutEffect::SwapForSingle } else { LayoutEffect::Changed }
            }
        }
    }

    fn activate(&mut self, side: PaneSide) -> LayoutEffect {
        let PaneLayout::Split { active } = self.layout else {
            return LayoutEffect::None;
        };
        // While the split is hidden the first pane owns the keyboard. Activating
        // either side must not overwrite the stored side the split returns to.
        if !self.wide_enough {
            return LayoutEffect::None;
        }
        if side == active {
            return LayoutEffect::None;
        }
        self.layout = PaneLayout::Split { active: side };
        LayoutEffect::Changed
    }

    fn viewport(&mut self, wide_enough: bool) -> LayoutEffect {
        if self.wide_enough == wide_enough {
            return LayoutEffect::None;
        }
        self.wide_enough = wide_enough;
        if !wide_enough && self.layout.active() == PaneSide::Second {
            LayoutEffect::FocusRepaired
        } else {
            LayoutEffect::Changed
        }
    }

    fn restore(&mut self, split: bool, active: PaneSide) -> LayoutEffect {
        let next = if split { PaneLayout::Split { active } } else { PaneLayout::Single };
        if next == self.layout {
            return LayoutEffect::None;
        }
        self.layout = next;
        if split {
            self.presence = PanePresence::Remembered;
        }
        LayoutEffect::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::{LayoutEffect, LayoutEvent, PaneLayout, PaneLayoutState, PaneSide};

    fn split(active: PaneSide) -> PaneLayoutState {
        PaneLayoutState::new(PaneLayout::Split { active })
    }

    #[test]
    fn single_resolves_to_the_first_pane() {
        let state = PaneLayoutState::new(PaneLayout::Single);
        assert_eq!(state.layout(), PaneLayout::Single);
        assert_eq!(state.stored_active(), PaneSide::First);
        assert_eq!(state.resolved_active(), PaneSide::First);
        assert!(!state.stops().split());
        assert_eq!(state.stops().active(), PaneSide::First);
    }

    #[test]
    fn split_always_names_one_valid_active_side() {
        for active in [PaneSide::First, PaneSide::Second] {
            let state = split(active);
            assert_eq!(state.layout(), PaneLayout::Split { active });
            assert_eq!(state.resolved_active(), active);
            assert!(state.stops().split());
            assert_eq!(state.stops().active(), active);
        }
    }

    #[test]
    fn first_enable_seeds_the_second_pane_then_later_enables_remember_it() {
        let mut state = PaneLayoutState::new(PaneLayout::Single);
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::SeedSecond);
        assert!(state.second_remembered());

        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::Changed);
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::Changed, "a remembered pane is not reseeded");
        assert!(state.is_split());
    }

    #[test]
    fn disabling_while_the_second_pane_is_active_requests_a_swap() {
        let mut state = split(PaneSide::Second);
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::SwapForSingle);
        assert_eq!(state.layout(), PaneLayout::Single);
        assert_eq!(state.resolved_active(), PaneSide::First);

        let mut first = split(PaneSide::First);
        assert_eq!(first.transition(LayoutEvent::Toggle), LayoutEffect::Changed);
    }

    #[test]
    fn disabling_on_a_narrow_viewport_does_not_swap_the_visible_pane() {
        let mut state = split(PaneSide::Second);
        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: false }), LayoutEffect::FocusRepaired);
        assert_eq!(state.resolved_active(), PaneSide::First, "the user is looking at the first pane");
        assert_eq!(
            state.transition(LayoutEvent::Toggle),
            LayoutEffect::Changed,
            "the hidden second pane must not swap the visible first one"
        );
    }

    #[test]
    fn a_request_that_changes_nothing_is_a_no_op() {
        let mut state = split(PaneSide::First);
        assert_eq!(state.transition(LayoutEvent::Activate(PaneSide::First)), LayoutEffect::None);
        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: true }), LayoutEffect::None);
        assert_eq!(state.transition(LayoutEvent::Restore { split: true, active: PaneSide::First }), LayoutEffect::None);

        let mut single = PaneLayoutState::new(PaneLayout::Single);
        assert_eq!(single.transition(LayoutEvent::Activate(PaneSide::Second)), LayoutEffect::None);
    }

    #[test]
    fn activating_a_side_moves_the_stored_active_side() {
        let mut state = split(PaneSide::First);
        assert_eq!(state.transition(LayoutEvent::Activate(PaneSide::Second)), LayoutEffect::Changed);
        assert_eq!(state.stored_active(), PaneSide::Second);
        assert_eq!(state.resolved_active(), PaneSide::Second);
    }

    #[test]
    fn a_narrow_viewport_hides_the_second_pane_but_keeps_the_stored_side() {
        let mut state = split(PaneSide::Second);
        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: false }), LayoutEffect::FocusRepaired);
        assert!(state.is_split(), "the split state is kept");
        assert!(!state.split_visible());
        assert_eq!(state.stored_active(), PaneSide::Second, "the stored side is kept");
        assert_eq!(state.resolved_active(), PaneSide::First, "focus repairs to the first pane");
        assert!(!state.stops().split());
        assert_eq!(state.stops().active(), PaneSide::First);

        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: true }), LayoutEffect::Changed);
        assert_eq!(state.resolved_active(), PaneSide::Second, "the split returns where it was");
    }

    #[test]
    fn a_hidden_second_pane_cannot_be_activated() {
        let mut state = split(PaneSide::First);
        state.transition(LayoutEvent::Viewport { wide_enough: false });
        assert_eq!(state.transition(LayoutEvent::Activate(PaneSide::Second)), LayoutEffect::None);
        assert_eq!(state.stored_active(), PaneSide::First);
    }

    #[test]
    fn activating_the_first_pane_while_narrow_keeps_the_stored_second_side() {
        let mut state = split(PaneSide::Second);
        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: false }), LayoutEffect::FocusRepaired);
        assert_eq!(state.transition(LayoutEvent::Activate(PaneSide::First)), LayoutEffect::None);
        assert_eq!(state.stored_active(), PaneSide::Second, "the hidden stored side is untouched");

        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: true }), LayoutEffect::Changed);
        assert_eq!(state.resolved_active(), PaneSide::Second);
    }

    #[test]
    fn a_constructed_split_is_already_remembered() {
        let mut state = split(PaneSide::Second);
        assert!(state.second_remembered());
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::SwapForSingle, "no reseed on a direct split");
    }

    #[test]
    fn default_matches_the_single_constructor() {
        assert_eq!(PaneLayoutState::default(), PaneLayoutState::new(PaneLayout::Single));
        let mut state = PaneLayoutState::default();
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::SeedSecond);
        assert!(state.split_visible(), "the default viewport starts wide enough");
    }

    #[test]
    fn narrowing_while_the_first_pane_is_active_only_resyncs() {
        let mut state = split(PaneSide::First);
        assert_eq!(state.transition(LayoutEvent::Viewport { wide_enough: false }), LayoutEffect::Changed);
        assert_eq!(state.resolved_active(), PaneSide::First);
    }

    #[test]
    fn restore_adopts_the_saved_shape_and_keeps_the_second_pane_remembered() {
        let mut state = PaneLayoutState::new(PaneLayout::Single);
        assert_eq!(
            state.transition(LayoutEvent::Restore { split: true, active: PaneSide::Second }),
            LayoutEffect::Changed
        );
        assert_eq!(state.layout(), PaneLayout::Split { active: PaneSide::Second });
        assert!(state.second_remembered());
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::SwapForSingle);

        let mut state = split(PaneSide::Second);
        assert_eq!(
            state.transition(LayoutEvent::Restore { split: false, active: PaneSide::Second }),
            LayoutEffect::Changed
        );
        assert_eq!(state.layout(), PaneLayout::Single, "not split forces the first pane");
        assert_eq!(state.stored_active(), PaneSide::First);
    }

    #[test]
    fn a_restored_second_record_marks_the_pane_remembered() {
        let mut state = PaneLayoutState::new(PaneLayout::Single);
        assert_eq!(state.transition(LayoutEvent::Remember), LayoutEffect::None);
        assert_eq!(state.transition(LayoutEvent::Toggle), LayoutEffect::Changed, "no reseed after a restore");
        assert!(state.second_remembered());
    }
}
