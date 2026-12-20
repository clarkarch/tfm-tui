//! The pure wheel and focus scroll glide for one file view.
//!
//! The glide owns whole vertical cells. It never touches a widget: the adapter
//! reads the live position, asks this phase for a step, writes the returned
//! position with `scroll_to`, then reports the landed position back.
//!
//! ## Shape
//!
//! A burst wakes with one cell written in the same transition as the event, so
//! the view reacts at once, then the rest drains along a straight time ramp
//! over the budget. The ramp is a position, not a per-tick increment: equal
//! frames write equal cells, a late frame catches up, and a notch arriving
//! mid-burst extends the target without dumping the queue on the next tick.
//! Only a fresh burst writes on its own transition. The fraction of a cell
//! already owed past the last write is carried in thousandths.
//!
//! ## States
//!
//! - `Idle`: no target, no owned position, no deadline. A file view starts and
//!   settles here.
//! - `Gliding { last, target, ahead, started, deadline }`: `last` is the cell
//!   the glide last wrote or observed, `target` is the destination, `ahead` is
//!   the progress past `last` in thousandths of a cell, `started` is the ramp
//!   origin, and `deadline` ends the drain. `target == last` holds only while a
//!   one-cell burst is armed and waiting for the next notch; the next tick
//!   settles it.
//!
//! ## Events
//!
//! - `Push`: one wheel notch, in signed cells. Open a fresh burst on `current`
//!   when the glide is idle, `current` is neither `last` nor `target`, or the
//!   notch reverses. Otherwise extend the target from the pending target and
//!   restart the window. Every target is capped at `current ± MAX_QUEUE_CELLS`.
//! - `Aim`: a keyboard focus reveal. A fresh burst on `current` to the caller's
//!   target. The caller keeps it only inside `MIN_GLIDE_CELLS..=MAX_GLIDE_CELLS`.
//! - `Advance`: one 60 Hz tick. Settle when `current` is external or already at
//!   `target`. Otherwise write the cell the ramp has reached, at most
//!   `MAX_STEP_CELLS` past `last`.
//! - `Written`: the cell a write asked for and the position the clamped view
//!   actually landed on. A landing on the request keeps the drain, a landing on
//!   the target settles, and any other clamp rebases on the landing and retries
//!   on the next tick.
//! - `Observe`: a position from the scroll hook. A position other than `last`
//!   is external, so settle.
//! - `Stop`: settle where the view stands, without a write.
//! - `Snap`: settle and write the target once.
//!
//! ## Invariants
//!
//! - `Idle` holds no target, owned position, or deadline.
//! - `Gliding` holds `last` on the reachable side of `target`, and
//!   `target != last` except in the one-cell arming window.
//! - `target` stays within `current ± MAX_QUEUE_CELLS`.
//! - Only a fresh burst writes in its own transition. No transition moves more
//!   than `MAX_STEP_CELLS` except a passed deadline, which writes the whole
//!   remainder once.
//! - The ramp covers the queued distance over the budget, so a burst drains
//!   over the budget instead of the first frame.
//! - `last` and `ahead` match the requested position after a step, including a
//!   step the adapter clamps.
//! - An external write settles or rebases, never fights.
//! - Reaching `target`, `Stop`, `Snap`, and an external position all settle in
//!   the same transition that observes them. A clamped write never settles, so
//!   a cell clamped before layout has run is retried instead of dropped.

use std::time::{Duration, Instant};

/// Thousandths of a cell, the unit of the carried ramp fraction.
const MILLI_CELL: u32 = 1_000;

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
    /// A burst drains from `last` toward `target` until `deadline`.
    Gliding {
        /// The cell last written or observed.
        last: u32,
        /// The destination cell.
        target: u32,
        /// The ramp progress past `last`, in thousandths of a cell.
        ahead: u32,
        /// The instant the ramp started.
        started: Instant,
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
        let GlidePhase::Gliding { last, target, .. } = self.phase else {
            return self.start(current, shift(current, delta), now, budget);
        };
        let external = current != last && current != target;
        let reversal = (target > current && delta < 0) || (target < current && delta > 0);
        if external || reversal {
            return self.start(current, shift(current, delta), now, budget);
        }
        self.extend(current, shift(target, delta), now, budget)
    }

    /// Aim at one focus target.
    ///
    /// A repaint can re-run the reveal for the same target while icon work is
    /// settling. Re-aiming the identical target would restart the budget on
    /// every frame and never let the ticker settle, so an identical target
    /// keeps the running burst.
    pub(crate) fn aim(&mut self, current: u32, target: u32, now: Instant, budget: Duration) -> GlideStep {
        if let GlidePhase::Gliding { target: held, .. } = self.phase
            && held == target
        {
            return GlideStep { write: None, gliding: true };
        }
        self.start(current, target, now, budget)
    }

    /// Run one tick against the live position.
    pub(crate) fn advance(&mut self, current: u32, now: Instant) -> GlideStep {
        let GlidePhase::Gliding { last, target, ahead, started, deadline } = self.phase else {
            return GlideStep::settled();
        };
        if current != last {
            self.phase = GlidePhase::Idle;
            return GlideStep::settled();
        }
        if current == target || now >= deadline {
            self.phase = GlidePhase::Idle;
            return GlideStep { write: Some(target), gliding: false };
        }
        let progress = ahead.saturating_add(ramp(last, target, ahead, started, deadline, now));
        let step = step_from(last, target, progress);
        if step == last {
            return GlideStep { write: None, gliding: true };
        }
        let owed = progress.saturating_sub(step.abs_diff(last).saturating_mul(MILLI_CELL));
        self.phase = GlidePhase::Gliding { last: step, target, ahead: owed, started, deadline };
        GlideStep { write: Some(step), gliding: true }
    }

    /// Record the write of `requested` onto `actual`.
    ///
    /// A write that landed where it asked keeps the drain. A landing on the
    /// target settles. Any other clamp rebases on the landing and keeps the
    /// deadline's remaining time, so a cell clamped before layout has run is
    /// retried on the next tick instead of dropping the burst.
    pub(crate) fn written(&mut self, requested: u32, actual: u32) -> GlideStep {
        let GlidePhase::Gliding { target, started, deadline, .. } = self.phase else {
            return GlideStep::settled();
        };
        if actual == requested {
            return GlideStep { write: None, gliding: true };
        }
        if actual == target {
            self.phase = GlidePhase::Idle;
            return GlideStep::settled();
        }
        self.phase = GlidePhase::Gliding { last: actual, target, ahead: 0, started, deadline };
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

    /// The ramp progress past `last`, in thousandths of a cell.
    fn progress_milli(&self, now: Instant) -> u32 {
        let GlidePhase::Gliding { last, target, ahead, started, deadline } = self.phase else {
            return 0;
        };
        ahead.saturating_add(ramp(last, target, ahead, started, deadline, now))
    }

    /// Open a fresh burst at `current` toward `target`.
    ///
    /// The first cell is written in this transition so the view reacts on the
    /// event; the rest drains over `budget`. A one-cell burst leaves the phase
    /// armed on that cell so the next notch extends it instead of writing a
    /// second cell at once.
    fn start(&mut self, current: u32, target: u32, now: Instant, budget: Duration) -> GlideStep {
        let target = clamp_target(current, target);
        if target == current {
            self.phase = GlidePhase::Idle;
            return GlideStep::settled();
        }
        if budget.is_zero() {
            self.phase = GlidePhase::Idle;
            return GlideStep { write: Some(target), gliding: false };
        }
        let first = if target > current {
            current.saturating_add(1).min(target)
        } else {
            current.saturating_sub(1).max(target)
        };
        let deadline = now.checked_add(budget).unwrap_or(now);
        self.phase = GlidePhase::Gliding { last: first, target, ahead: 0, started: now, deadline };
        GlideStep { write: Some(first), gliding: first != target }
    }

    /// Extend an armed burst from the pending cell and restart its window.
    fn extend(&mut self, current: u32, target: u32, now: Instant, budget: Duration) -> GlideStep {
        let target = clamp_target(current, target);
        let ahead = self.progress_milli(now);
        let base = carried_cell(current, target, ahead);
        if target == base {
            return GlideStep { write: None, gliding: true };
        }
        let deadline = now.checked_add(budget).unwrap_or(now);
        let GlidePhase::Gliding { last, .. } = self.phase else {
            return self.start(current, target, now, budget);
        };
        self.phase = GlidePhase::Gliding { last, target, ahead, started: now, deadline };
        GlideStep { write: None, gliding: true }
    }
}

/// The cell a carried ramp fraction points at, in the burst's direction.
fn carried_cell(base: u32, target: u32, ahead: u32) -> u32 {
    if target >= base { base.saturating_add(ahead / MILLI_CELL) } else { base.saturating_sub(ahead / MILLI_CELL) }
}

/// Move one base by a signed delta, saturating.
fn shift(base: u32, delta: i32) -> u32 {
    if delta >= 0 { base.saturating_add(delta.unsigned_abs()) } else { base.saturating_sub(delta.unsigned_abs()) }
}

/// Clamp one target to `anchor ± MAX_QUEUE_CELLS`.
fn clamp_target(anchor: u32, target: u32) -> u32 {
    target.clamp(anchor.saturating_sub(MAX_QUEUE_CELLS), anchor.saturating_add(MAX_QUEUE_CELLS))
}

/// Milliseconds in one duration, saturating.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The thousandths of a cell the ramp has covered since `started`, never past
/// the remaining distance.
fn ramp(last: u32, target: u32, ahead: u32, started: Instant, deadline: Instant, now: Instant) -> u32 {
    let budget = millis(deadline.saturating_duration_since(started)).max(1);
    let elapsed = millis(now.saturating_duration_since(started));
    let distance = target.abs_diff(last).saturating_mul(MILLI_CELL).saturating_sub(ahead);
    u32::try_from(u64::from(distance).saturating_mul(elapsed) / budget).unwrap_or(u32::MAX)
}

/// The cell at one ramp progress, never past the target or `MAX_STEP_CELLS` past
/// `last`.
fn step_from(last: u32, target: u32, progress: u32) -> u32 {
    let cells = progress / MILLI_CELL;
    if target > last {
        last.saturating_add(cells).min(target).min(last.saturating_add(MAX_STEP_CELLS))
    } else {
        last.saturating_sub(cells).max(target).max(last.saturating_sub(MAX_STEP_CELLS))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Glide, GlidePhase, MAX_GLIDE_CELLS, MAX_QUEUE_CELLS, MAX_STEP_CELLS, MIN_GLIDE_CELLS, shift, step_from,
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

    /// Push one notch and stand in for the view landing where it asked.
    fn push_landed(glide: &mut Glide, current: &mut u32, delta: i32, now: Instant) {
        let step = glide.push(*current, delta, now, BUDGET);
        if let Some(cell) = step.write {
            *current = cell;
            let landed = glide.written(cell, cell);
            assert_eq!(landed.write, None);
        }
    }

    /// Run whole frames, recording the cell written on each, until the glide
    /// settles or `frames` runs out.
    fn drain(glide: &mut Glide, start: Instant, mut at: u32, frames: u32) -> Vec<(Duration, u32)> {
        let mut writes = Vec::new();
        for frame in 1..=frames {
            if !glide.is_gliding() {
                break;
            }
            let now = start + FRAME * frame;
            let step = glide.advance(at, now);
            let Some(next) = step.write else { continue };
            writes.push((now - start, next));
            at = next;
            let _ = glide.written(next, next);
        }
        writes
    }

    #[test]
    fn an_idle_push_writes_the_first_cell_and_arms() {
        let start = base();
        let mut glide = Glide::new();
        assert!(!glide.is_gliding());
        let step = glide.push(10, 3, start, BUDGET);
        assert_eq!(step.write, Some(11), "the notch reacts in the event");
        assert!(step.gliding);
        assert_eq!(target_of(&glide), 13);
    }

    #[test]
    fn a_burst_is_spaced_over_the_budget() {
        let start = base();
        let mut glide = Glide::new();
        assert_eq!(glide.push(0, 3, start, BUDGET).write, Some(1));

        let quiet = glide.advance(1, start + FRAME);
        assert_eq!(quiet.write, None, "16 ms in, the first cell still holds");

        let halfway = glide.advance(1, start + BUDGET / 2);
        assert_eq!(halfway.write, Some(2), "half the budget moves one cell");
        let kept = glide.written(2, 2);
        assert!(kept.gliding);

        let last = glide.advance(2, start + BUDGET);
        assert_eq!(last.write, Some(3));
        assert!(!last.gliding);
    }

    #[test]
    fn a_three_cell_burst_takes_the_whole_budget() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(0, 3, start, BUDGET);
        let writes = drain(&mut glide, start, 1, 40);
        assert_eq!(writes.iter().map(|(_, cell)| *cell).collect::<Vec<_>>(), vec![2, 3]);
        let (arrival, _) = writes.last().copied().unwrap_or((Duration::ZERO, 0));
        assert!(arrival + FRAME >= BUDGET, "the burst is not dumped early, got {arrival:?}");
    }

    #[test]
    fn a_lone_cell_moves_once_and_settles() {
        let start = base();
        let mut glide = Glide::new();
        let step = glide.push(5, 1, start, BUDGET);
        assert_eq!(step.write, Some(6));
        assert!(!step.gliding, "one cell is already whole");
        let settled = glide.advance(6, start + FRAME);
        assert_eq!(settled.write, Some(6));
        assert!(!glide.is_gliding());
        assert_eq!(glide, Glide { phase: GlidePhase::Idle });
    }

    #[test]
    fn a_passed_deadline_writes_the_target_once() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(0, 24, start, BUDGET);
        let step = glide.advance(1, start + BUDGET);
        assert_eq!(step.write, Some(24));
        assert!(!step.gliding);
        assert!(!glide.is_gliding());
    }

    #[test]
    fn a_clamped_write_retries_and_a_landing_on_the_target_settles() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(2, 3, start, BUDGET);
        let stuck = glide.written(3, 2);
        assert!(stuck.gliding, "a clamped no-move is retried on the next tick");
        assert_eq!(target_of(&glide), 5);

        let mut glide = Glide::new();
        glide.push(2, 4, start, BUDGET);
        let landed = glide.written(3, 6);
        assert!(!landed.gliding, "a landing on the target settles");
        assert!(!glide.is_gliding());

        let mut glide = Glide::new();
        glide.push(2, 4, start, BUDGET);
        let short = glide.written(5, 4);
        assert!(short.gliding, "a short clamp rebases instead of settling");
        assert_eq!(target_of(&glide), 6);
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
        let external = glide.advance(20, start + FRAME);
        assert_eq!(external.write, None);
        assert!(!glide.is_gliding());

        let push = glide.push(20, 2, start + FRAME, BUDGET);
        assert_eq!(push.write, Some(21), "the notch rebases on the external cell");
        assert!(push.gliding);
        assert_eq!(target_of(&glide), 22);
    }

    #[test]
    fn a_reversal_crosses_the_owned_cell_without_a_jump() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(10, 5, start, BUDGET);
        assert_eq!(glide.advance(11, start + FRAME).write, None);
        let push = glide.push(11, -2, start + FRAME, BUDGET);
        assert_eq!(push.write, Some(10), "the reversal steps back one cell");
        assert_eq!(target_of(&glide), 9);
        let step = glide.advance(10, start + 2 * FRAME);
        assert_eq!(step.write, None, "a queued cell is not doubled by the reversal");
    }

    #[test]
    fn a_push_during_a_burst_keeps_the_cadence() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(0, 3, start, BUDGET);
        let push = glide.push(1, 1, start + FRAME, BUDGET);
        assert_eq!(push.write, None, "a notch mid-burst only extends the target");
        assert_eq!(target_of(&glide), 4);
        let early = glide.advance(1, start + 2 * FRAME);
        assert_eq!(early.write, None, "the extended target does not hurry the ramp");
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
        let mut at = 0;
        for _ in 0..100 {
            push_landed(&mut glide, &mut at, 1, start);
        }
        assert_eq!(target_of(&glide), at + MAX_QUEUE_CELLS);

        for _ in 0..100 {
            push_landed(&mut glide, &mut at, -1, start);
        }
        let settled = glide.advance(at, start + FRAME);
        assert_eq!(settled.write, Some(0), "at the top a backward notch settles");
        assert!(!glide.is_gliding());
        assert_eq!(glide, Glide::new());
    }

    #[test]
    fn a_repeated_aim_at_the_same_target_keeps_the_running_burst() {
        let start = base();
        let mut glide = Glide::new();
        let first = glide.aim(0, 6, start, BUDGET);
        assert!(first.gliding);

        let second = glide.aim(1, 6, start + BUDGET / 2, BUDGET);

        assert_eq!(second.write, None, "an identical target writes nothing");
        assert!(second.gliding, "the burst keeps its original deadline");
        let settled = glide.advance(1, start + BUDGET * 2);
        assert_eq!(settled.write, Some(6), "the original deadline still settles it");
        assert!(!settled.gliding);
    }

    #[test]
    fn aim_caps_the_distance_and_zero_budget_writes_instantly() {
        let start = base();
        let mut glide = Glide::new();
        let step = glide.aim(10, 100, start, BUDGET);
        assert_eq!(step.write, Some(11));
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
    fn a_late_frame_catches_up_at_the_step_cap() {
        let start = base();
        let mut glide = Glide::new();
        glide.push(0, 12, start, BUDGET);
        // A 100 ms stall covers more than the cap allows in one write.
        let step = glide.advance(1, start + BUDGET * 5 / 8);
        assert_eq!(step.write, Some(1 + MAX_STEP_CELLS));
        let mut at = 1 + MAX_STEP_CELLS;
        let _ = glide.written(at, at);
        for frame in 1..=10 {
            if !glide.is_gliding() {
                break;
            }
            let step = glide.advance(at, start + BUDGET * 5 / 8 + FRAME * frame);
            let Some(next) = step.write else { continue };
            assert!(next.abs_diff(at) <= MAX_STEP_CELLS);
            at = next;
            let _ = glide.written(next, next);
        }
        assert_eq!(at, 12, "the stall still lands on the target");
    }

    #[test]
    fn step_from_never_passes_the_target_or_the_cap() {
        assert_eq!(step_from(10, 30, 2_500), 12);
        assert_eq!(step_from(10, 12, 2_500), 12);
        assert_eq!(step_from(30, 10, 2_500), 28);
        assert_eq!(step_from(30, 28, 2_500), 28);
        assert_eq!(step_from(10, 30, 400), 10);
    }

    #[test]
    fn a_carried_fraction_follows_the_burst_direction() {
        assert_eq!(super::carried_cell(10, 15, 1_500), 11, "forward adds the whole cells");
        assert_eq!(super::carried_cell(10, 5, 1_500), 9, "backward subtracts them");
        assert_eq!(super::carried_cell(10, 5, 999), 10, "a sub-cell fraction moves nothing");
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
