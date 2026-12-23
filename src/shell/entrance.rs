//! The pure entrance and exit transition model for one surface.
//!
//! The engine owns timing and per-item math only. It never sees a widget, a
//! color, or a cell: an adapter asks for a [`Frame`], then writes each item's
//! opacity and translate onto the item root. Progress and easing are integer
//! thousandths, so a frame is exact and repeatable.
//!
//! ## States
//!
//! - `Stable`: no transition. A surface starts and settles here.
//! - `Transition { entering, leaving, token }`: one run under one token. Its
//!   [`Phase`] is `Leaving` until every leaving item ends, then `Entering`
//!   until every entering item ends, then `Settled`.
//!
//! ## Events
//!
//! - `Replace`: a document replacement. From `Stable` it starts a transition.
//!   From `Transition` the old spans settle immediately and a new token starts,
//!   so a late tick from the old run is ignored.
//! - `Sync`: a rebuild mounted new items during a transition. Existing ids keep
//!   their start offsets, new ids take the remaining stagger slots, and the
//!   clock and token stay.
//! - `Frame`: one tick. It returns the current frame and settles the state on
//!   the exact frame that reaches the end.
//! - `Cancel`: a frozen window or a drag. Both spans settle at once.
//!
//! ## Invariants
//!
//! - A disabled spec never runs: `Replace` settles and returns no token.
//! - The exit runs first and the entrance never overlaps it. During `Leaving`
//!   every entering paint is opacity 0 at full slide, whatever `fade` says.
//! - The exit retraces the entrance curve:
//!   `eased_exit(p) = 1 - eased_enter(1 - p)`.
//! - The exit paints opacity `100 - fade * p` and translate `slide * p`, and
//!   plays the stagger order backward: the last item starts first at
//!   `spread - offset`. At `p = 1` it reaches `100 - fade`, exactly where the
//!   entrance starts.
//! - The total duration is the leaving span's end plus the entering span's end.
//! - A frame carries no ids. Its entering paints align with the entering list
//!   the caller supplied to `Replace` or `Sync`, and its leaving paints align
//!   with the leaving list it supplied to `Replace`. Same order, same length.
//! - An entering item starts at its stagger offset and ends exactly at
//!   `start + duration`. At the end its eased progress is exactly whole.
//! - Stagger offsets span `0..=duration * stagger / 100`; one item, or stagger
//!   0, starts every item at 0.
//! - A stale token returns no frame and changes nothing.
//! - The settling frame reports `Phase::Settled`; no frame follows it.

use crate::config::animation::AnimationSpec;

/// Whole progress in thousandths.
const WHOLE: u32 = 1_000;

/// The phase of one transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The old document is leaving; the new one is fully hidden.
    Leaving,
    /// The old document is gone and the new one enters.
    Entering,
    /// Nothing runs.
    Settled,
}

impl Phase {
    /// Whether the transition is over.
    #[must_use]
    pub const fn is_settled(self) -> bool {
        matches!(self, Self::Settled)
    }
}

/// One item inside a span, carrying its identity and stagger offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanItem<I> {
    id: I,
    start_ms: u32,
}

impl<I> SpanItem<I> {
    /// The item identity.
    #[must_use]
    pub const fn id(&self) -> &I {
        &self.id
    }

    /// The item's start offset in milliseconds.
    #[must_use]
    pub const fn start_ms(&self) -> u32 {
        self.start_ms
    }
}

/// One half of a transition: its items, duration, and stagger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span<I> {
    items: Vec<SpanItem<I>>,
    /// The time one item takes once it starts.
    duration_ms: u32,
    /// The stagger spread, kept so the span ends exactly at its budget.
    spread_ms: u32,
    /// The whole span budget.
    budget_ms: u32,
    stagger: u8,
}

impl<I> Span<I> {
    /// Build one span that ends exactly at `budget_ms`.
    ///
    /// With `n > 1` items and stagger `s`, the spread is
    /// `budget * s / (100 + s)` and one item lasts the rest, so
    /// `duration + spread == budget`. One item or `s = 0` keeps the whole
    /// budget for the item.
    fn new(ids: Vec<I>, budget_ms: u32, stagger: u8) -> Self {
        let mut span = Self { items: Vec::new(), duration_ms: budget_ms, spread_ms: 0, budget_ms, stagger };
        span.resync(ids);
        span
    }

    /// Replace the identities and recompute every stagger offset.
    fn resync(&mut self, ids: Vec<I>) {
        let count = ids.len();
        (self.duration_ms, self.spread_ms) = span_metrics(self.budget_ms, self.stagger, count);
        let spread = self.spread_ms;
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        let divisor = count.saturating_sub(1).max(1);
        self.items.clear();
        for (position, id) in ids.into_iter().enumerate() {
            let position = u32::try_from(position).unwrap_or(u32::MAX);
            self.items.push(SpanItem { id, start_ms: spread.saturating_mul(position) / divisor });
        }
    }

    /// Play the stagger order backward: the last item starts first.
    ///
    /// One item clamps to its own slot, so it keeps start 0.
    fn reverse(&mut self) {
        if self.items.len() <= 1 {
            return;
        }
        let spread = self.spread();
        for item in &mut self.items {
            item.start_ms = spread.saturating_sub(item.start_ms);
        }
    }

    /// Re-apply a rebuilt list, keeping the offset of every id already present.
    ///
    /// A streamed page appends rows, so a mounted row must not jump backward
    /// when the count changes. A new id starts at its stagger slot, but never
    /// before an item already in the list, and never past the spread. With one
    /// item the spread is 0, so a synced-down item is pulled to 0 and cannot
    /// end past the budget.
    fn sync(&mut self, ids: Vec<I>)
    where
        I: PartialEq,
    {
        // A page can change the count, so the budget metrics change with it.
        (self.duration_ms, self.spread_ms) = span_metrics(self.budget_ms, self.stagger, ids.len());
        let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        let spread = self.spread();
        let divisor = count.saturating_sub(1).max(1);
        let mut old: Vec<Option<SpanItem<I>>> = self.items.drain(..).map(Some).collect();
        let mut items: Vec<(SpanItem<I>, bool)> = Vec::with_capacity(ids.len());
        for (position, id) in ids.into_iter().enumerate() {
            let position = u32::try_from(position).unwrap_or(u32::MAX);
            let found = old.iter().position(|entry| entry.as_ref().is_some_and(|item| item.id == id));
            match found.and_then(|index| old.get_mut(index)).and_then(Option::take) {
                Some(item) => items.push((item, false)),
                None => items.push((SpanItem { id, start_ms: spread.saturating_mul(position) / divisor }, true)),
            }
        }
        let mut last = 0;
        for (item, is_new) in &mut items {
            if *is_new {
                item.start_ms = item.start_ms.max(last).min(spread);
            } else if spread == 0 {
                // One item: any old start would push the end past the budget.
                item.start_ms = 0;
            }
            last = last.max(item.start_ms);
        }
        // A reorder keeps every id but changes the order, so the preserved
        // starts can arrive out of order. Re-normalize against the new spread
        // and order: sort the starts, rescale them into the spread when a
        // shrink lowered it, then hand them back in list order. An append has
        // an already sorted list, so its items never jump.
        let mut starts: Vec<u32> = items.iter().map(|(item, _)| item.start_ms).collect();
        starts.sort_unstable();
        let max = starts.last().copied().unwrap_or(0);
        if max > spread {
            for start in &mut starts {
                *start = start.saturating_mul(spread) / max;
            }
        }
        for ((item, _), start) in items.iter_mut().zip(starts) {
            item.start_ms = start;
        }
        self.items = items.into_iter().map(|(item, _)| item).collect();
    }

    /// The full stagger spread in milliseconds.
    fn spread(&self) -> u32 {
        self.spread_ms
    }

    /// The span items.
    #[must_use]
    pub fn items(&self) -> &[SpanItem<I>] {
        &self.items
    }

    /// The last instant any item is still moving, or 0 for an empty span.
    fn end_ms(&self) -> u32 {
        self.items.iter().map(|item| item.start_ms.saturating_add(self.duration_ms)).max().unwrap_or(0)
    }
}

/// The current transition data.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Transition<I> {
    entering: Span<I>,
    leaving: Span<I>,
    token: u64,
    fade: u8,
    slide: u16,
}

impl<I> Transition<I> {
    /// The instant the leaving span's last item ends.
    fn leaving_end(&self) -> u32 {
        self.leaving.end_ms()
    }

    /// The instant the entering span's last item ends, relative to its start.
    fn entering_end(&self) -> u32 {
        self.entering.end_ms()
    }

    /// The instant the whole run ends.
    fn end(&self) -> u32 {
        self.leaving_end().saturating_add(self.entering_end())
    }

    /// The phase at one elapsed instant.
    fn phase(&self, elapsed_ms: u32) -> Phase {
        if elapsed_ms < self.leaving_end() {
            Phase::Leaving
        } else if elapsed_ms < self.end() {
            Phase::Entering
        } else {
            Phase::Settled
        }
    }
}

/// The phase of one surface's transition.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EntranceState<I> {
    /// Nothing runs.
    Stable,
    /// One run under one token.
    Transition(Transition<I>),
}

/// One item's paint values for a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paint {
    progress: u8,
    opacity: u8,
    translate: u16,
}

impl Paint {
    /// The eased progress in percent.
    #[must_use]
    pub const fn progress(self) -> u8 {
        self.progress
    }

    /// The opacity percent to paint.
    #[must_use]
    pub const fn opacity(self) -> u8 {
        self.opacity
    }

    /// The translate magnitude in cells.
    ///
    /// The adapter applies the sign: an entering item travels toward its
    /// resting cell, and a leaving item travels away from it.
    #[must_use]
    pub const fn translate(self) -> u16 {
        self.translate
    }
}

/// One transition tick's paint values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    token: u64,
    phase: Phase,
    entering: Vec<Paint>,
    leaving: Vec<Paint>,
}

impl Frame {
    /// The transition token.
    #[must_use]
    pub const fn token(&self) -> u64 {
        self.token
    }

    /// The phase this frame belongs to.
    #[must_use]
    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// Whether the ticker should stay armed.
    #[must_use]
    pub const fn running(&self) -> bool {
        !self.phase.is_settled()
    }

    /// The entering paints, aligned with the supplied entering items.
    #[must_use]
    pub fn entering(&self) -> &[Paint] {
        &self.entering
    }

    /// The leaving paints, aligned with the supplied leaving items.
    ///
    /// Empty once the leaving phase ends, because the old document is gone.
    #[must_use]
    pub fn leaving(&self) -> &[Paint] {
        &self.leaving
    }
}

/// The pure transition machine for one surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entrance<I> {
    state: EntranceState<I>,
    next_token: u64,
}

impl<I> Default for Entrance<I> {
    fn default() -> Self {
        Self::new()
    }
}

impl<I> Entrance<I> {
    /// Start stable.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: EntranceState::Stable, next_token: 0 }
    }

    /// Whether a transition is running.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        matches!(&self.state, EntranceState::Transition(_))
    }

    /// The running token, if any.
    #[must_use]
    pub const fn token(&self) -> Option<u64> {
        match &self.state {
            EntranceState::Stable => None,
            EntranceState::Transition(transition) => Some(transition.token),
        }
    }

    /// Replace the document and start a fresh token.
    ///
    /// `entering` is the new document and `leaving` is the old one. A disabled
    /// spec, or two empty halves, settles at once and returns no token. The
    /// exit always runs first when a leaving span exists.
    pub fn replace(&mut self, entering: Vec<I>, leaving: Vec<I>, spec: &AnimationSpec) -> Option<u64> {
        if !spec.enabled() {
            self.state = EntranceState::Stable;
            return None;
        }
        let total = u32::from(spec.ms());
        let entering = if total == 0 { Vec::new() } else { entering };
        let leaving = if spec.exit() { leaving } else { Vec::new() };
        if entering.is_empty() && leaving.is_empty() {
            self.state = EntranceState::Stable;
            return None;
        }
        // `ms` is the whole wait. When both halves paint they split it, with
        // the remainder on the entrance so the total is exact; a closing
        // overlay with no entering items gives the exit the whole budget.
        let leaving_runs = !leaving.is_empty();
        let split = leaving_runs && !entering.is_empty();
        let leaving_budget = if leaving_runs { if split { total / 2 } else { total } } else { 0 };
        let entering_budget = if split {
            total - total / 2
        } else if leaving_runs {
            0
        } else {
            total
        };
        self.next_token = self.next_token.wrapping_add(1);
        let token = self.next_token;
        let mut leaving = Span::new(leaving, leaving_budget, spec.stagger());
        leaving.reverse();
        let entering = Span::new(entering, entering_budget, spec.stagger());
        self.state =
            EntranceState::Transition(Transition { entering, leaving, token, fade: spec.fade(), slide: spec.slide() });
        Some(token)
    }

    /// Re-apply the current transition to a rebuilt item list.
    ///
    /// Existing ids keep their stagger offsets, so a streamed page never moves
    /// a mounted row's progress backward. The clock and token stay.
    pub fn sync(&mut self, entering: Vec<I>)
    where
        I: PartialEq,
    {
        if let EntranceState::Transition(transition) = &mut self.state {
            transition.entering.sync(entering);
        }
    }

    /// Settle both halves at once.
    pub fn cancel(&mut self) {
        self.state = EntranceState::Stable;
    }

    /// Advance to one tick and return its frame.
    ///
    /// `ease` maps thousandths of linear progress to thousandths of eased
    /// progress. A stale token returns `None`.
    pub fn frame(&mut self, token: u64, elapsed_ms: u32, ease: impl Fn(u32) -> u32) -> Option<Frame> {
        let EntranceState::Transition(transition) = &self.state else {
            return None;
        };
        if transition.token != token {
            return None;
        }
        let phase = transition.phase(elapsed_ms);
        let leaving = if phase == Phase::Leaving {
            transition
                .leaving
                .items()
                .iter()
                .map(|item| {
                    let progress =
                        exit_progress_milli(elapsed_ms, item.start_ms, transition.leaving.duration_ms, &ease);
                    let opacity = 100_u32.saturating_sub((u32::from(transition.fade) * progress + WHOLE / 2) / WHOLE);
                    let translate = u32::from(transition.slide) * progress / WHOLE;
                    paint(progress, opacity, translate)
                })
                .collect()
        } else {
            Vec::new()
        };
        let entering = if phase == Phase::Leaving {
            // Strict sequencing: nothing of the new document shows while the
            // old one is still leaving, whatever the fade strength.
            transition.entering.items().iter().map(|_| paint(0, 0, u32::from(transition.slide))).collect()
        } else {
            let elapsed = elapsed_ms.saturating_sub(transition.leaving_end());
            transition
                .entering
                .items()
                .iter()
                .map(|item| {
                    let progress = progress_milli(elapsed, item.start_ms, transition.entering.duration_ms, &ease);
                    let opacity =
                        100_u32.saturating_sub((u32::from(transition.fade) * (WHOLE - progress) + WHOLE / 2) / WHOLE);
                    let translate = u32::from(transition.slide) * (WHOLE - progress) / WHOLE;
                    paint(progress, opacity, translate)
                })
                .collect()
        };
        let frame = Frame { token, phase, entering, leaving };
        if phase.is_settled() {
            self.state = EntranceState::Stable;
        }
        Some(frame)
    }
}

/// The item duration and stagger spread for one span budget.
fn span_metrics(budget_ms: u32, stagger: u8, count: usize) -> (u32, u32) {
    if count <= 1 || stagger == 0 {
        return (budget_ms, 0);
    }
    let spread = budget_ms.saturating_mul(u32::from(stagger)) / (100 + u32::from(stagger));
    (budget_ms.saturating_sub(spread), spread)
}

/// Build one paint value from integer thousandths and percents.
fn paint(progress: u32, opacity: u32, translate: u32) -> Paint {
    Paint {
        progress: u8::try_from(progress / 10).unwrap_or(100),
        opacity: u8::try_from(opacity).unwrap_or(100),
        translate: u16::try_from(translate).unwrap_or(u16::MAX),
    }
}

/// One item's eased entrance progress in thousandths, exact at both ends.
fn progress_milli(elapsed_ms: u32, start_ms: u32, duration_ms: u32, ease: &impl Fn(u32) -> u32) -> u32 {
    if duration_ms == 0 || elapsed_ms >= start_ms.saturating_add(duration_ms) {
        return WHOLE;
    }
    let elapsed = elapsed_ms.saturating_sub(start_ms);
    let linear = u32::try_from(u64::from(elapsed) * u64::from(WHOLE) / u64::from(duration_ms)).unwrap_or(WHOLE);
    ease(linear).min(WHOLE)
}

/// One item's eased exit progress: the entrance curve mirrored.
fn exit_progress_milli(elapsed_ms: u32, start_ms: u32, duration_ms: u32, ease: &impl Fn(u32) -> u32) -> u32 {
    if duration_ms == 0 || elapsed_ms >= start_ms.saturating_add(duration_ms) {
        return WHOLE;
    }
    let elapsed = elapsed_ms.saturating_sub(start_ms);
    let linear = u32::try_from(u64::from(elapsed) * u64::from(WHOLE) / u64::from(duration_ms)).unwrap_or(WHOLE);
    let mirrored = WHOLE.saturating_sub(linear);
    WHOLE.saturating_sub(ease(mirrored).min(WHOLE))
}

#[cfg(test)]
mod tests {
    use super::{Entrance, EntranceState, Phase, exit_progress_milli};
    use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};

    fn spec(surface: AnimationSurface) -> crate::config::AnimationSpec {
        AnimationSettings::default().spec(surface)
    }

    fn enabled(surface: AnimationSurface) -> crate::config::AnimationSpec {
        let mut settings = AnimationSettings::default();
        settings.set(surface, AnimationValue::Enabled(true));
        settings.spec(surface)
    }

    fn items(ids: &[&'static str]) -> Vec<&'static str> {
        ids.to_vec()
    }

    fn linear(progress: u32) -> u32 {
        progress
    }

    #[test]
    fn a_disabled_spec_never_runs() {
        let mut entrance = Entrance::new();
        let files = spec(AnimationSurface::Files);
        assert_eq!(entrance.replace(items(&["a"]), items(&["b"]), &files), None);
        assert!(!entrance.is_running());
        assert_eq!(entrance.frame(1, 0, linear), None);
    }

    #[test]
    fn zero_durations_settle_at_once() {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Ms(0));
        let mut entrance = Entrance::new();
        assert_eq!(entrance.replace(items(&["a"]), Vec::new(), &settings.spec(files)), None);
        assert!(!entrance.is_running());
    }

    #[test]
    fn a_replacement_runs_the_exit_first_then_enters() {
        let files = enabled(AnimationSurface::Files);
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["new"]), items(&["old"]), &files).expect("runs");
        let ms = u32::from(files.ms());
        let half = ms / 2;
        let enter = ms - half;

        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.phase(), Phase::Leaving);
        assert_eq!(frame.entering().first().map(|p| p.opacity()), Some(0), "the new document is hidden");
        assert_eq!(frame.entering().first().map(|p| p.translate()), Some(files.slide()));
        assert_eq!(frame.leaving().first().map(|p| p.opacity()), Some(100));

        let frame = entrance.frame(token, half - 1, linear).expect("a frame");
        assert_eq!(frame.phase(), Phase::Leaving, "the entering half has not started");
        assert_eq!(frame.entering().first().map(|p| p.opacity()), Some(0));

        let frame = entrance.frame(token, half, linear).expect("a frame");
        assert_eq!(frame.phase(), Phase::Entering, "the exit is complete");
        assert!(frame.leaving().is_empty(), "the old document is gone");
        assert_eq!(frame.entering().first().map(|p| p.progress()), Some(0));

        let frame = entrance.frame(token, half + enter / 2, linear).expect("a frame");
        assert_eq!(frame.entering().first().map(|p| p.progress()), Some(50));

        let frame = entrance.frame(token, ms, linear).expect("the final frame");
        assert_eq!(frame.phase(), Phase::Settled);
        assert!(!frame.running());
        assert_eq!(frame.entering().first().map(|p| p.opacity()), Some(100));
        assert_eq!(frame.entering().first().map(|p| p.translate()), Some(0));
        assert!(!entrance.is_running());
    }

    #[test]
    fn a_soft_fade_never_shows_the_entering_half_during_the_exit() {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Fade(40));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["new"]), items(&["old"]), &settings.spec(files)).expect("runs");
        let half = u32::from(settings.spec(files).ms()) / 2;
        let frame = entrance.frame(token, half - 1, linear).expect("a frame");
        assert_eq!(frame.phase(), Phase::Leaving);
        assert_eq!(
            frame.entering().first().map(|p| p.opacity()),
            Some(0),
            "a soft fade still starts fully hidden, not at 60"
        );
    }

    #[test]
    fn the_exit_reverses_the_entrance_axes() {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Fade(40));
        settings.set(files, AnimationValue::Slide(2));
        settings.set(files, AnimationValue::Ms(100));
        settings.set(files, AnimationValue::Stagger(0));
        let mut entrance = Entrance::new();
        let token = entrance.replace(Vec::new(), items(&["old"]), &settings.spec(files)).expect("runs");

        let frame = entrance.frame(token, 0, linear).expect("a frame");
        let paint = frame.leaving().first().expect("one leaving item");
        assert_eq!((paint.opacity(), paint.translate()), (100, 0));

        let frame = entrance.frame(token, 50, linear).expect("a frame");
        let paint = frame.leaving().first().expect("one leaving item");
        assert_eq!((paint.opacity(), paint.translate()), (80, 1), "opacity 100 - fade * p, travel slide * p");

        // The eased exit is the entrance curve mirrored.
        let quad = |p: u32| p * p / 1000;
        assert_eq!(exit_progress_milli(500, 0, 1000, &quad), 1000 - quad(500));
    }

    #[test]
    fn the_exit_reverses_the_stagger_order() {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        entrance.replace(Vec::new(), items(&["a", "b", "c"]), &settings.spec(files)).expect("runs");

        let EntranceState::Transition(transition) = &entrance.state else {
            panic!("a transition");
        };
        let mut starts = Vec::new();
        for item in transition.leaving.items() {
            starts.push(item.start_ms());
        }
        assert_eq!(starts, vec![50, 25, 0], "the last item starts first");
    }

    #[test]
    fn every_axis_alone_and_combined() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));

        // Fade only.
        settings.set(files, AnimationValue::Slide(0));
        settings.set(files, AnimationValue::Stagger(0));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a"]), Vec::new(), &settings.spec(files)).expect("fade runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        let item = frame.entering().first().expect("one item");
        assert_eq!(item.opacity(), 0, "fade 100 starts invisible");
        assert_eq!(item.translate(), 0);

        // Slide only.
        settings.set(files, AnimationValue::Fade(0));
        settings.set(files, AnimationValue::Slide(4));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a"]), Vec::new(), &settings.spec(files)).expect("slide runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        let item = frame.entering().first().expect("one item");
        assert_eq!(item.opacity(), 100);
        assert_eq!(item.translate(), 4);

        // Stagger only.
        settings.set(files, AnimationValue::Slide(0));
        settings.set(files, AnimationValue::Stagger(50));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a", "b", "c"]), Vec::new(), &settings.spec(files)).expect("stagger runs");
        let frame = entrance.frame(token, 50, linear).expect("a frame");
        let progresses: Vec<u8> = frame.entering().iter().map(|paint| paint.progress()).collect();
        // spread 33, duration 67: item starts 0, 16, 33.
        assert_eq!(progresses, vec![74, 50, 25], "starts spread over the half budget");

        // Fade plus slide plus stagger.
        settings.set(files, AnimationValue::Fade(100));
        settings.set(files, AnimationValue::Slide(2));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a", "b"]), Vec::new(), &settings.spec(files)).expect("all axes run");
        let frame = entrance.frame(token, 50, linear).expect("a frame");
        let second = frame.entering().get(1).expect("the second item");
        assert_eq!(second.progress(), 25);
        assert_eq!(second.opacity(), 25);
        assert_eq!(second.translate(), 1);
    }

    #[test]
    fn stagger_offsets_stay_inside_the_spread() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a", "b", "c", "d"]), Vec::new(), &settings.spec(files)).expect("runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.entering().len(), 4);
        // spread 50, duration 50: at 50 ms the first item is done and the
        // last has just started.
        let frame = entrance.frame(token, 50, linear).expect("a frame");
        let progresses: Vec<u8> = frame.entering().iter().map(|paint| paint.progress()).collect();
        assert_eq!(progresses, vec![100, 68, 34, 0]);
    }

    #[test]
    fn one_item_clamps_stagger_to_itself() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["only"]), Vec::new(), &settings.spec(files)).expect("runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.entering().first().map(|paint| paint.progress()), Some(0));
    }

    #[test]
    fn sync_keeps_existing_offsets_and_appends_new_items() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a", "b"]), Vec::new(), &settings.spec(files)).expect("runs");
        let before: Vec<u8> = entrance
            .frame(token, 50, linear)
            .expect("a frame")
            .entering()
            .iter()
            .map(|paint| paint.progress())
            .collect();
        assert_eq!(before, vec![100, 0]);
        entrance.sync(items(&["a", "b", "c", "d", "e"]));
        assert_eq!(entrance.token(), Some(token), "the token stays");
        let after: Vec<u8> = entrance
            .frame(token, 50, linear)
            .expect("a frame")
            .entering()
            .iter()
            .map(|paint| paint.progress())
            .collect();
        assert_eq!(after, vec![100, 0, 0, 0, 0], "new items start no earlier than the last mounted one");
        assert_eq!(&after[..2], &before[..], "the first two never jump");
    }

    #[test]
    fn a_reorder_renormalizes_to_a_monotonic_stagger() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a", "b", "c"]), Vec::new(), &settings.spec(files)).expect("runs");

        entrance.sync(items(&["c", "a", "b"]));

        // A later item never starts before an earlier one, so its progress can
        // never exceed the progress before it.
        let progresses: Vec<u8> = entrance
            .frame(token, 50, linear)
            .expect("a frame")
            .entering()
            .iter()
            .map(|paint| paint.progress())
            .collect();
        assert!(progresses.windows(2).all(|pair| pair[0] >= pair[1]), "starts stay ordered: {progresses:?}");
    }

    #[test]
    fn a_shrink_pulls_every_start_inside_the_new_spread() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance.replace(items(&["a", "b", "c", "d"]), Vec::new(), &settings.spec(files)).expect("runs");

        entrance.sync(items(&["d"]));

        // One item has spread 0, so its start is pulled to 0 and half the
        // duration is half progress. A kept start of 50 would report 0.
        let progress =
            entrance.frame(token, 50, linear).expect("a frame").entering().first().map(|paint| paint.progress());
        assert_eq!(progress, Some(50), "the kept start is re-normalized into the new spread");
    }

    #[test]
    fn a_replacement_invalidates_the_old_token() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let first = entrance.replace(items(&["a"]), Vec::new(), &files).expect("first");
        let second = entrance.replace(items(&["b"]), Vec::new(), &files).expect("second");
        assert_ne!(first, second);
        assert_eq!(entrance.frame(first, 0, linear), None, "the late tick is ignored");
        assert!(entrance.frame(second, 0, linear).is_some());
    }

    #[test]
    fn a_leaving_only_run_settles_after_the_exit() {
        let files = enabled(AnimationSurface::Files);
        let mut entrance = Entrance::new();
        let token = entrance.replace(Vec::new(), items(&["old"]), &files).expect("runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.phase(), Phase::Leaving);
        let frame = entrance.frame(token, u32::from(files.ms()), linear).expect("the final frame");
        assert_eq!(frame.phase(), Phase::Settled);
        assert!(!frame.running());
        assert!(!entrance.is_running());
    }

    #[test]
    fn an_ease_is_applied_but_the_end_stays_exact() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let token = entrance.replace(items(&["a"]), Vec::new(), &files).expect("runs");
        let halfway = entrance.frame(token, u32::from(files.ms()) / 2, |_| 250).expect("a frame");
        assert_eq!(halfway.entering().first().map(|paint| paint.progress()), Some(25));
        let end = entrance.frame(token, u32::from(files.ms()), |_| 250).expect("the final frame");
        assert_eq!(end.entering().first().map(|paint| paint.progress()), Some(100), "the end bypasses the ease");
    }

    #[test]
    fn cancel_settles_both_spans() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let token = entrance.replace(items(&["new"]), items(&["old"]), &files).expect("runs");
        entrance.cancel();
        assert!(!entrance.is_running());
        assert_eq!(entrance.frame(token, 0, linear), None);
    }
    #[test]
    fn the_total_wait_is_ms_with_and_without_the_exit() {
        for exit in [true, false] {
            let mut settings = AnimationSettings::default();
            let files = AnimationSurface::Files;
            settings.set(files, AnimationValue::Enabled(true));
            settings.set(files, AnimationValue::Exit(exit));
            settings.set(files, AnimationValue::Stagger(100));
            settings.set(files, AnimationValue::Fade(100));
            settings.set(files, AnimationValue::Slide(2));
            settings.set(files, AnimationValue::Ms(100));
            let spec = settings.spec(files);

            let mut entrance = Entrance::new();
            let token = entrance.replace(items(&["a", "b"]), items(&["c", "d"]), &spec).expect("runs");
            let frame = entrance.frame(token, 100, linear).expect("the final frame");
            assert_eq!(frame.phase(), Phase::Settled, "exit {exit}: the wait ends exactly at ms");
            assert!(!entrance.is_running());

            let mut entrance = Entrance::new();
            let token = entrance.replace(items(&["a", "b"]), items(&["c", "d"]), &spec).expect("runs");
            if exit {
                let frame = entrance.frame(token, 49, linear).expect("a frame");
                assert_eq!(frame.phase(), Phase::Leaving, "just before the leaving end");
                let frame = entrance.frame(token, 50, linear).expect("a frame");
                assert_eq!(frame.phase(), Phase::Entering, "the exit half used its half");
            } else {
                let frame = entrance.frame(token, 0, linear).expect("a frame");
                assert_eq!(frame.phase(), Phase::Entering, "no exit runs");
            }
        }
    }
}
