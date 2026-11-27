//! The pure wheel and focus scroll glide for one file view.
//!
//! The glide owns whole vertical cells. It never touches a widget: the adapter
//! reads the live position, asks this phase for a step, writes the returned
//! position with `scroll_to`, then reports the landed position back.
//!
//! ## States
//!
//! - `Idle`: no target, no owned position, no deadline. A file view starts and
//!   settles here.
//! - `Gliding { last, target, deadline }`: `last` is the cell the glide last
//!   observed or wrote, `target` is the destination, and `deadline` ends the
//!   drain.
//!
//! ## Events
//!
//! - `Push`: one wheel notch, in signed cells. Rebase on `current` when it is
//!   neither `last` nor `target`, then extend `target` from the owned base,
//!   capped at `current ± MAX_QUEUE_CELLS`.
//! - `Aim`: a keyboard focus reveal. Same rebase and cap, then set the caller's
//!   target. The caller keeps it only inside `MIN_GLIDE_CELLS..=MAX_GLIDE_CELLS`.
//! - `Advance`: one 60 Hz tick. Settle when `current` is external or already at
//!   `target`. Otherwise write a step from the remaining time and distance.
//! - `Written`: the position the clamped view actually landed on after a write.
//!   A clamped no-move settles; a clamped move rebases on the landing.
//! - `Observe`: a position from the scroll hook. A position other than `last`
//!   is external, so settle.
//! - `Stop`: settle where the view stands, without a write.
//! - `Snap`: settle and write the target once.
//!
//! ## Invariants
//!
//! - `Idle` holds no target, owned position, or deadline.
//! - `Gliding` always holds `target != last`.
//! - `target` stays within `last ± MAX_QUEUE_CELLS`.
//! - `Advance` writes at least one cell and at most `MAX_STEP_CELLS`, never
//!   past `target`. A passed deadline writes the whole remainder once.
//! - `last` equals the landed position after every write, including a clamped
//!   one.
//! - An external write settles or rebases, never fights.
//! - Reaching `target`, a clamped no-move, `Stop`, `Snap`, and an external
//!   position all settle in the same transition that observes them.

use std::time::{Duration, Instant};

/// The most cells one burst may accumulate.
pub(crate) const MAX_QUEUE_CELLS: u32 = 24;

/// The most cells one tick may write.
pub(crate) const MAX_STEP_CELLS: u32 = 4;

/// A focus reveal at this distance or more snaps instead of gliding.
pub(crate) const MAX_GLIDE_CELLS: u32 = 24;

/// A focus reveal at this distance or less snaps instead of gliding.
pub(crate) const MIN_GLIDE_CELLS: u32 = 2;

/// What one transition asks the adapter to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GlideStep {
    /// The whole cell to write, when the transition produces one.
    pub(crate) write: Option<u32>,
    /// Whether the glide still needs a ticker after this transition.
    pub(crate) gliding: bool,
}

impl GlideStep {
    /// A settled transition with no write.
    const fn settled() -> Self {
        Self { write: None, gliding: false }
    }
}

/// The phase of one view's scroll glide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum GlidePhase {
    /// No glide is running.
    #[default]
    Idle,
    /// A glide drains toward `target` until `deadline`.
    Gliding {
        /// The cell last observed or written.
        last: u32,
        /// The destination cell.
        target: u32,
        /// The instant the drain ends.
        deadline: Instant,
    },
}

/// The pure glide machine for one file view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Glide {
    phase: GlidePhase,
}

impl Glide {
    /// Start idle.
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self { phase: GlidePhase::Idle }
    }

    /// The current phase, for tests and adapter assertions.
    #[cfg(test)]
    pub(crate) const fn phase(&self) -> GlidePhase {
        self.phase
    }

    /// Whether a glide is running.
    #[must_use]
    pub(crate) const fn is_gliding(&self) -> bool {
        matches!(self.phase, GlidePhase::Gliding { .. })
    }

    /// Handle one wheel notch.
    pub(crate) fn push(&mut self, current: u32, delta: i32, now: Instant, budget: Duration) -> GlideStep {
        let base = self.rebase(current, delta);
        let target = clamp_target(current, shift(base, delta));
        self.arm_or_settle(current, target, now, budget)
    }

    /// Aim at one caller-chosen focus target.
    pub(crate) fn aim(&mut self, current: u32, target: u32, now: Instant, budget: Duration) -> GlideStep {
        let target = clamp_target(current, target);
        self.arm_or_settle(current, target, now, budget)
    }

    /// Run one tick against the live position.
    pub(crate) fn advance(&mut self, current: u32, now: Instant, elapsed: Duration) -> GlideStep {
        let GlidePhase::Gliding { last, target, deadline } = self.phase else {
            return GlideStep::settled();
        };
        if current != last || current == target {
            self.phase = GlidePhase::Idle;
            return GlideStep::settled();
        }
        if now >= deadline {
            self.phase = GlidePhase::Idle;
            return GlideStep { write: Some(target), gliding: false };
        }
        let next = next_step(current, target, now, deadline, elapsed);
        GlideStep { write: Some(next), gliding: true }
    }

    /// Record the position the clamped view actually landed on after a write.
    pub(crate) fn written(&mut self, actual: u32) -> GlideStep {
        let GlidePhase::Gliding { last, target, deadline } = self.phase else {
            return GlideStep::settled();
        };
        if actual == last || actual == target {
            self.phase = GlidePhase::Idle;
            return GlideStep::settled();
        }
        self.phase = GlidePhase::Gliding { last: actual, target, deadline };
        GlideStep { write: None, gliding: true }
    }

    /// Observe a scroll-hook position.
    pub(crate) fn observe(&mut self, position: u32) -> GlideStep {
        let GlidePhase::Gliding { last, .. } = self.phase else {
            return GlideStep::settled();
        };
        if position != last {
            self.phase = GlidePhase::Idle;
        }
        GlideStep::settled()
    }

    /// Settle where the view stands, without a write.
    pub(crate) fn stop(&mut self) -> GlideStep {
        self.phase = GlidePhase::Idle;
        GlideStep::settled()
    }

    /// Settle and write the target, if one is held.
    pub(crate) fn snap(&mut self) -> GlideStep {
        let GlidePhase::Gliding { target, .. } = self.phase else {
            return GlideStep::settled();
        };
        self.phase = GlidePhase::Idle;
        GlideStep { write: Some(target), gliding: false }
    }

    /// The base a push extends from, rebasing on an external position or a
    /// reversal of direction.
    fn rebase(&mut self, current: u32, delta: i32) -> u32 {
        let GlidePhase::Gliding { last, target, .. } = self.phase else {
            return current;
        };
        if current != last && current != target {
            return current;
        }
        let forward = target > current;
        let backward = target < current;
        if (forward && delta < 0) || (backward && delta > 0) {
            return current;
        }
        target
    }

    fn arm_or_settle(&mut self, current: u32, target: u32, now: Instant, budget: Duration) -> GlideStep {
        if target == current {
            self.phase = GlidePhase::Idle;
            return GlideStep::settled();
        }
        if budget.is_zero() {
            self.phase = GlidePhase::Idle;
            return GlideStep { write: Some(target), gliding: false };
        }
        let deadline = now.checked_add(budget).unwrap_or(now);
        self.phase = GlidePhase::Gliding { last: current, target, deadline };
        GlideStep { write: None, gliding: true }
    }
}

/// Move one base by a signed delta, saturating.
fn shift(base: u32, delta: i32) -> u32 {
    if delta >= 0 { base.saturating_add(delta.unsigned_abs()) } else { base.saturating_sub(delta.unsigned_abs()) }
}

/// Clamp one target to `anchor ± MAX_QUEUE_CELLS`.
fn clamp_target(anchor: u32, target: u32) -> u32 {
    target.clamp(anchor.saturating_sub(MAX_QUEUE_CELLS), anchor.saturating_add(MAX_QUEUE_CELLS))
}

/// The next whole-cell step from the remaining time and distance.
///
/// The fraction of the remaining distance that the elapsed interval covers is
/// rounded up, so the glide arrives inside the budget and never stalls on a
/// fraction below one cell. Late frames catch up instead of crawling.
fn next_step(current: u32, target: u32, now: Instant, deadline: Instant, elapsed: Duration) -> u32 {
    let remaining = target.abs_diff(current);
    let remaining_ms = deadline.saturating_duration_since(now).as_millis().max(1);
    let elapsed_ms = elapsed.as_millis();
    let covered = u128::from(remaining)
        .saturating_mul(elapsed_ms)
        .div_ceil(remaining_ms)
        .min(u128::from(MAX_STEP_CELLS))
        .min(u128::from(remaining))
        .max(1);
    let step = u32::try_from(covered).unwrap_or(MAX_STEP_CELLS);
    if target > current { current.saturating_add(step).min(target) } else { current.saturating_sub(step).max(target) }
}

#[cfg(test)]
mod tests {
    use super::{
        Glide, GlidePhase, MAX_GLIDE_CELLS, MAX_QUEUE_CELLS, MAX_STEP_CELLS, MIN_GLIDE_CELLS, next_step, shift,
    };
    use std::time::{Duration, Instant};

    const BUDGET: Duration = Duration::from_millis(160);
    const FRAME: Duration = Duration::from_millis(16);

    fn base() -> Instant {
        Instant::now()
    }

    fn target_of(glide: &Glide) -> u32 {
        match glide.phase() {
            GlidePhase::Gliding { target, .. } => target,
            GlidePhase::Idle => panic!("expected a glide, got idle"),
        }
    }

    #[test]
    fn idle_push_starts_a_glide_and_arms() {
        let mut glide = Glide::new();
        assert!(!glide.is_gliding());
        let step = glide.push(10, 3, base(), BUDGET);
        assert!(step.gliding);
        assert_eq!(step.write, None);
        assert_eq!(target_of(&glide), 13);
        assert!(glide.is_gliding());
    }

    #[test]
    fn a_24_cell_budget_writes_three_cells_at_sixteen_ms() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(0, 24, start, BUDGET);
        let step = glide.advance(0, start + FRAME, FRAME);
        assert_eq!(step.write, Some(3));
        assert!(step.gliding);
        let landed = glide.written(3);
        assert!(landed.gliding);

        let mut at = start + FRAME;
        let mut position = 3;
        while glide.is_gliding() {
            at += FRAME;
            let step = glide.advance(position, at, FRAME);
            let Some(next) = step.write else { break };
            assert!(next.abs_diff(position) <= MAX_STEP_CELLS);
            position = next.min(24);
            let _ = glide.written(position);
            assert!(at <= start + BUDGET, "the glide arrives inside the budget");
        }
        assert_eq!(position, 24);
        assert!(!glide.is_gliding());
    }

    #[test]
    fn a_lone_cell_moves_once_and_settles() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(5, 1, start, BUDGET);
        let step = glide.advance(5, start + FRAME, FRAME);
        assert_eq!(step.write, Some(6));
        let settled = glide.written(6);
        assert!(!settled.gliding);
        assert!(!glide.is_gliding());
        assert_eq!(glide, Glide { phase: GlidePhase::Idle });
    }

    #[test]
    fn a_passed_deadline_writes_the_target_once() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(0, 24, start, BUDGET);
        let step = glide.advance(0, start + BUDGET, FRAME);
        assert_eq!(step.write, Some(24));
        assert!(!step.gliding);
        assert!(!glide.is_gliding());
    }

    #[test]
    fn a_clamped_write_without_movement_settles() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(2, 3, start, BUDGET);
        let step = glide.advance(2, start + FRAME, FRAME);
        assert!(step.write.is_some());
        let landed = glide.written(2);
        assert!(!landed.gliding);
        assert!(!glide.is_gliding());
    }

    #[test]
    fn an_external_position_stops_and_a_push_rebases() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(10, 5, start, BUDGET);
        let observed = glide.observe(20);
        assert!(!observed.gliding);
        assert!(!glide.is_gliding());

        glide.push(10, 5, start, BUDGET);
        let external = glide.advance(20, start + FRAME, FRAME);
        assert_eq!(external.write, None);
        assert!(!glide.is_gliding());

        let push = glide.push(20, 2, start + FRAME, BUDGET);
        assert!(push.gliding);
        assert_eq!(target_of(&glide), 22, "the notch rebases on the external cell");
        let step = glide.advance(20, start + 2 * FRAME, FRAME);
        assert_eq!(step.write, Some(21));
    }

    #[test]
    fn a_reversal_crosses_the_owned_cell_without_a_jump() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(10, 5, start, BUDGET);
        glide.advance(10, start + FRAME, FRAME);
        glide.written(11);
        let push = glide.push(11, -2, start + FRAME, BUDGET);
        assert!(push.gliding);
        assert_eq!(target_of(&glide), 9);
        let step = glide.advance(11, start + 2 * FRAME, FRAME);
        assert_eq!(step.write, Some(10), "the reversal steps back over the owned cell");
    }

    #[test]
    fn stop_settles_without_a_write_and_snap_writes_once() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(1, 5, start, BUDGET);
        let stopped = glide.stop();
        assert_eq!(stopped.write, None);
        assert!(!stopped.gliding);

        glide.push(1, 5, start, BUDGET);
        let snapped = glide.snap();
        assert_eq!(snapped.write, Some(6));
        assert!(!snapped.gliding);
        assert!(!glide.is_gliding());
    }

    #[test]
    fn the_target_stays_inside_the_queue_cap() {
        let start = base();
        let mut glide = Glide::new();
        for _ in 0..100 {
            glide.push(0, 1, start, BUDGET);
        }
        assert_eq!(target_of(&glide), MAX_QUEUE_CELLS);

        for _ in 0..100 {
            glide.push(0, -1, start, BUDGET);
        }
        assert!(!glide.is_gliding(), "at the top a backward notch settles");
        assert_eq!(glide, Glide::new());
    }

    #[test]
    fn aim_caps_the_distance_and_zero_budget_writes_instantly() {
        let start = base();
        let mut glide = Glide::new();
        glide.aim(10, 100, start, BUDGET);
        assert_eq!(target_of(&glide), 10 + MAX_QUEUE_CELLS);

        let step = glide.aim(10, 14, start, Duration::ZERO);
        assert_eq!(step.write, Some(14));
        assert!(!step.gliding);
        assert!(!glide.is_gliding());
    }

    #[test]
    fn an_aim_at_the_current_cell_stays_idle() {
        let mut glide = Glide::new();
        let step = glide.aim(9, 9, base(), BUDGET);
        assert_eq!(step.write, None);
        assert!(!step.gliding);
    }

    #[test]
    fn a_step_never_exceeds_the_cap_and_always_moves() {
        let start = base();
        assert_eq!(next_step(0, 24, start, start + BUDGET, FRAME * 10), MAX_STEP_CELLS);
        assert_eq!(next_step(0, 24, start, start + BUDGET, Duration::from_millis(1)), 1);
        assert_eq!(next_step(24, 0, start, start + BUDGET, FRAME), 21);
    }

    #[test]
    fn shift_saturates_at_both_ends() {
        assert_eq!(shift(0, -1), 0);
        assert_eq!(shift(u32::MAX, 1), u32::MAX);
        assert_eq!(shift(10, -3), 7);
    }

    #[test]
    fn the_focus_thresholds_are_two_and_twenty_four() {
        assert_eq!(MIN_GLIDE_CELLS, 2);
        assert_eq!(MAX_GLIDE_CELLS, MAX_QUEUE_CELLS);
    }
}
