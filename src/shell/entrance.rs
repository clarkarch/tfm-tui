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
//! - `Transition { entering, leaving, token }`: both halves run at once.
//!   `entering` is the new document, `leaving` is the old one, and `token` names
//!   this run. Each span carries its item identities, their start offsets for
//!   stagger, its duration, and its stagger percent.
//!
//! ## Events
//!
//! - `Replace`: a document replacement. From `Stable` it starts a transition.
//!   From `Transition` the old spans settle immediately and a new token starts,
//!   so a late tick from the old run is ignored. Its [`Overlap`] chooses whether
//!   the entering span shares the clock (`Together`) or waits for the leaving
//!   span's last item to end (`AfterExit`).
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
//! - A frame carries no ids. Its entering paints align with the entering list
//!   the caller supplied to `Replace` or `Sync`, and its leaving paints align
//!   with the leaving list it supplied to `Replace`. Same order, same length.
//! - An item starts at its stagger offset and ends exactly at
//!   `start + duration`. At the end its eased progress is exactly whole, so an
//!   entering item paints opacity 100 and translate 0.
//! - Stagger offsets span `0..=duration * stagger / 100`; one item, or stagger
//!   0, starts every item at 0.
//! - Exit uses the same axes in reverse: opacity falls toward the background
//!   and translate grows away from the resting cell. A finished leaving item
//!   paints opacity 0 at full travel, and the settling frame carries none.
//! - A stale token returns no frame and changes nothing.
//! - The settling frame reports `running == false`; no frame follows it.

use crate::config::animation::AnimationSpec;

/// Whole progress in thousandths.
const WHOLE: u32 = 1_000;

/// How an entering span relates to the leaving one in the same transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overlap {
    /// Both halves run on the same clock.
    #[default]
    Together,
    /// The entering span starts only after the leaving span ends.
    AfterExit,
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
    duration_ms: u32,
    stagger: u8,
}

impl<I> Span<I> {
    /// Build one span, spreading item starts over the stagger percent.
    fn new(ids: Vec<I>, duration_ms: u16, stagger: u8) -> Self {
        let mut span = Self { items: Vec::new(), duration_ms: u32::from(duration_ms), stagger };
        span.resync(ids);
        span
    }

    /// Replace the identities and recompute every stagger offset.
    fn resync(&mut self, ids: Vec<I>) {
        let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        let spread = self.spread();
        let divisor = count.saturating_sub(1).max(1);
        self.items.clear();
        for (position, id) in ids.into_iter().enumerate() {
            let position = u32::try_from(position).unwrap_or(u32::MAX);
            self.items.push(SpanItem { id, start_ms: spread.saturating_mul(position) / divisor });
        }
    }

    /// Push every item's start later by `delay_ms`.
    fn delay(&mut self, delay_ms: u32) {
        for item in &mut self.items {
            item.start_ms = item.start_ms.saturating_add(delay_ms);
        }
    }

    /// Re-apply a rebuilt list, keeping the offset of every id already present.
    ///
    /// A streamed page appends rows, so a mounted row must not jump backward
    /// when the count changes. New ids take the stagger slot of their position.
    fn sync(&mut self, ids: Vec<I>)
    where
        I: PartialEq,
    {
        let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        let spread = self.spread();
        let divisor = count.saturating_sub(1).max(1);
        let mut old: Vec<Option<SpanItem<I>>> = self.items.drain(..).map(Some).collect();
        let mut items = Vec::with_capacity(ids.len());
        for (position, id) in ids.into_iter().enumerate() {
            let position = u32::try_from(position).unwrap_or(u32::MAX);
            let found = old.iter().position(|entry| entry.as_ref().is_some_and(|item| item.id == id));
            match found.and_then(|index| old.get_mut(index)).and_then(Option::take) {
                Some(item) => items.push(item),
                None => items.push(SpanItem { id, start_ms: spread.saturating_mul(position) / divisor }),
            }
        }
        self.items = items;
    }

    /// The full stagger spread in milliseconds.
    fn spread(&self) -> u32 {
        self.duration_ms.saturating_mul(u32::from(self.stagger)) / 100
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

/// The phase of one surface's transition.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EntranceState<I> {
    /// Nothing runs.
    Stable,
    /// Both halves run under one token.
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
    running: bool,
    entering: Vec<Paint>,
    leaving: Vec<Paint>,
}

impl Frame {
    /// The transition token.
    #[must_use]
    pub const fn token(&self) -> u64 {
        self.token
    }

    /// Whether the ticker should stay armed.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.running
    }

    /// The entering paints, aligned with the supplied entering items.
    #[must_use]
    pub fn entering(&self) -> &[Paint] {
        &self.entering
    }

    /// The leaving paints, aligned with the supplied leaving items.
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
    /// spec, or two empty halves, settles at once and returns no token.
    pub fn replace(
        &mut self,
        entering: Vec<I>,
        leaving: Vec<I>,
        spec: &AnimationSpec,
        overlap: Overlap,
    ) -> Option<u64> {
        if !spec.enabled() {
            self.state = EntranceState::Stable;
            return None;
        }
        let leaving_ms = if spec.exit() { spec.exit_ms() } else { 0 };
        let entering = if spec.ms() == 0 { Vec::new() } else { entering };
        let leaving = if leaving_ms == 0 { Vec::new() } else { leaving };
        if entering.is_empty() && leaving.is_empty() {
            self.state = EntranceState::Stable;
            return None;
        }
        self.next_token = self.next_token.wrapping_add(1);
        let token = self.next_token;
        let leaving = Span::new(leaving, leaving_ms, spec.stagger());
        let mut entering = Span::new(entering, spec.ms(), spec.stagger());
        if overlap == Overlap::AfterExit {
            entering.delay(leaving.end_ms());
        }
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
        let entering: Vec<Paint> = transition
            .entering
            .items()
            .iter()
            .map(|item| {
                let progress = progress_milli(elapsed_ms, item.start_ms, transition.entering.duration_ms, &ease);
                let opacity =
                    100_u32.saturating_sub((u32::from(transition.fade) * (WHOLE - progress) + WHOLE / 2) / WHOLE);
                let translate = u32::from(transition.slide) * (WHOLE - progress) / WHOLE;
                paint(progress, opacity, translate)
            })
            .collect();
        let leaving: Vec<Paint> = transition
            .leaving
            .items()
            .iter()
            .map(|item| {
                let progress = progress_milli(elapsed_ms, item.start_ms, transition.leaving.duration_ms, &ease);
                if progress >= WHOLE {
                    // A finished leaving item is gone even when fade is soft.
                    return paint(WHOLE, 0, u32::from(transition.slide));
                }
                let opacity = 100_u32.saturating_sub(u32::from(transition.fade) * progress / WHOLE);
                let translate = u32::from(transition.slide) * progress / WHOLE;
                paint(progress, opacity, translate)
            })
            .collect();
        let end = transition.entering.end_ms().max(transition.leaving.end_ms());
        let running = elapsed_ms < end;
        let mut frame = Frame { token, running, entering, leaving };
        if !running {
            frame.leaving.clear();
            self.state = EntranceState::Stable;
        }
        Some(frame)
    }
}

/// Build one paint value from integer thousandths and percents.
fn paint(progress: u32, opacity: u32, translate: u32) -> Paint {
    Paint {
        progress: u8::try_from(progress / 10).unwrap_or(100),
        opacity: u8::try_from(opacity).unwrap_or(100),
        translate: u16::try_from(translate).unwrap_or(u16::MAX),
    }
}

/// One item's eased progress in thousandths, exact at both ends.
fn progress_milli(elapsed_ms: u32, start_ms: u32, duration_ms: u32, ease: &impl Fn(u32) -> u32) -> u32 {
    if duration_ms == 0 || elapsed_ms >= start_ms.saturating_add(duration_ms) {
        return WHOLE;
    }
    let elapsed = elapsed_ms.saturating_sub(start_ms);
    let linear = u32::try_from(u64::from(elapsed) * u64::from(WHOLE) / u64::from(duration_ms)).unwrap_or(WHOLE);
    ease(linear).min(WHOLE)
}

#[cfg(test)]
mod tests {
    use super::{Entrance, Overlap};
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
        assert_eq!(entrance.replace(items(&["a"]), items(&["b"]), &files, Overlap::Together), None);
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
        assert_eq!(entrance.replace(items(&["a"]), Vec::new(), &settings.spec(files), Overlap::Together), None);
        assert!(!entrance.is_running());
    }

    #[test]
    fn exit_disabled_drops_the_old_items() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let token =
            entrance.replace(items(&["new"]), items(&["old"]), &files, Overlap::Together).expect("entrance runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.leaving().len(), 0);
        assert_eq!(frame.entering().len(), 1);
    }

    #[test]
    fn exit_enabled_runs_both_halves() {
        let mut entrance = Entrance::new();
        let toast = spec(AnimationSurface::Toast);
        let token = entrance.replace(items(&["new"]), items(&["old"]), &toast, Overlap::Together).expect("toast runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.entering().len(), 1);
        assert_eq!(frame.leaving().len(), 1);
        assert_eq!(frame.leaving().first().map(|paint| paint.opacity()), Some(100));
        assert_eq!(frame.leaving().first().map(|paint| paint.translate()), Some(0));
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
        let token =
            entrance.replace(items(&["a"]), Vec::new(), &settings.spec(files), Overlap::Together).expect("fade runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        let item = frame.entering().first().expect("one item");
        assert_eq!(item.opacity(), 0, "fade 100 starts invisible");
        assert_eq!(item.translate(), 0);

        // Slide only.
        settings.set(files, AnimationValue::Fade(0));
        settings.set(files, AnimationValue::Slide(4));
        let mut entrance = Entrance::new();
        let token =
            entrance.replace(items(&["a"]), Vec::new(), &settings.spec(files), Overlap::Together).expect("slide runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        let item = frame.entering().first().expect("one item");
        assert_eq!(item.opacity(), 100);
        assert_eq!(item.translate(), 4);

        // Stagger only.
        settings.set(files, AnimationValue::Slide(0));
        settings.set(files, AnimationValue::Stagger(50));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance
            .replace(items(&["a", "b", "c"]), Vec::new(), &settings.spec(files), Overlap::Together)
            .expect("stagger runs");
        let frame = entrance.frame(token, 50, linear).expect("a frame");
        let progresses: Vec<u8> = frame.entering().iter().map(|paint| paint.progress()).collect();
        assert_eq!(progresses, vec![50, 25, 0], "starts spread over half the duration");

        // Fade plus slide plus stagger.
        settings.set(files, AnimationValue::Fade(100));
        settings.set(files, AnimationValue::Slide(2));
        let mut entrance = Entrance::new();
        let token = entrance
            .replace(items(&["a", "b"]), Vec::new(), &settings.spec(files), Overlap::Together)
            .expect("all axes run");
        let frame = entrance.frame(token, 50, linear).expect("a frame");
        let second = frame.entering().get(1).expect("the second item");
        assert_eq!(second.progress(), 0);
        assert_eq!(second.opacity(), 0);
        assert_eq!(second.translate(), 2);
    }

    #[test]
    fn stagger_offsets_stay_inside_the_spread() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        settings.set(files, AnimationValue::Ms(100));
        let mut entrance = Entrance::new();
        let token = entrance
            .replace(items(&["a", "b", "c", "d"]), Vec::new(), &settings.spec(files), Overlap::Together)
            .expect("runs");
        let frame = entrance.frame(token, 0, linear).expect("a frame");
        assert_eq!(frame.entering().len(), 4);
        // At 100 ms the first item is done, the last has just started.
        let frame = entrance.frame(token, 100, linear).expect("a frame");
        let progresses: Vec<u8> = frame.entering().iter().map(|paint| paint.progress()).collect();
        assert_eq!(progresses, vec![100, 67, 34, 0]);
    }

    #[test]
    fn one_item_clamps_stagger_to_itself() {
        let files = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(files, AnimationValue::Enabled(true));
        settings.set(files, AnimationValue::Stagger(100));
        let mut entrance = Entrance::new();
        let token =
            entrance.replace(items(&["only"]), Vec::new(), &settings.spec(files), Overlap::Together).expect("runs");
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
        let token =
            entrance.replace(items(&["a", "b"]), Vec::new(), &settings.spec(files), Overlap::Together).expect("runs");
        let before: Vec<u8> = entrance
            .frame(token, 50, linear)
            .expect("a frame")
            .entering()
            .iter()
            .map(|paint| paint.progress())
            .collect();
        assert_eq!(before, vec![50, 0]);
        entrance.sync(items(&["a", "b", "c", "d", "e"]));
        assert_eq!(entrance.token(), Some(token), "the token stays");
        let after: Vec<u8> = entrance
            .frame(token, 50, linear)
            .expect("a frame")
            .entering()
            .iter()
            .map(|paint| paint.progress())
            .collect();
        assert_eq!(after, vec![50, 0, 0, 0, 0], "the mounted rows keep their offsets");
        assert_eq!(&after[..2], &before[..], "the first two never jump");
    }

    #[test]
    fn a_replacement_invalidates_the_old_token() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let first = entrance.replace(items(&["a"]), Vec::new(), &files, Overlap::Together).expect("first");
        let second = entrance.replace(items(&["b"]), Vec::new(), &files, Overlap::Together).expect("second");
        assert_ne!(first, second);
        assert_eq!(entrance.frame(first, 0, linear), None, "the late tick is ignored");
        assert!(entrance.frame(second, 0, linear).is_some());
    }

    #[test]
    fn the_end_frame_is_exact_and_nothing_follows_it() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let token = entrance.replace(items(&["a"]), Vec::new(), &files, Overlap::Together).expect("runs");
        let frame = entrance.frame(token, 10_000, linear).expect("the final frame");
        assert!(!frame.running());
        let item = frame.entering().first().expect("one item");
        assert_eq!(item.progress(), 100);
        assert_eq!(item.opacity(), 100);
        assert_eq!(item.translate(), 0);
        assert!(!entrance.is_running());
        assert_eq!(entrance.frame(token, 10_001, linear), None, "no frame after settle");
    }

    #[test]
    fn a_soft_fade_exit_paints_fully_gone() {
        let toast = AnimationSurface::Toast;
        let mut settings = AnimationSettings::default();
        settings.set(toast, AnimationValue::Fade(60));
        settings.set(toast, AnimationValue::Ms(200));
        settings.set(toast, AnimationValue::ExitMs(100));
        let mut entrance = Entrance::new();
        let token = entrance
            .replace(items(&["new"]), items(&["old"]), &settings.spec(toast), Overlap::Together)
            .expect("toast runs");
        // The leaving half ends before the entering half.
        let mid = entrance.frame(token, 100, linear).expect("a frame");
        assert!(mid.running());
        for paint in mid.leaving() {
            assert_eq!(paint.opacity(), 0, "a finished exit is invisible, not 40 percent");
            assert_eq!(paint.translate(), settings.spec(toast).slide());
        }
        let end = entrance.frame(token, 200, linear).expect("the final frame");
        assert!(!end.running());
        assert_eq!(end.leaving().len(), 0, "the settling frame carries no leaving paint");
    }

    #[test]
    fn an_ease_is_applied_but_the_end_stays_exact() {
        let mut entrance = Entrance::new();
        let files = enabled(AnimationSurface::Files);
        let token = entrance.replace(items(&["a"]), Vec::new(), &files, Overlap::Together).expect("runs");
        let halfway = entrance.frame(token, u32::from(files.ms()) / 2, |_| 250).expect("a frame");
        assert_eq!(halfway.entering().first().map(|paint| paint.progress()), Some(25));
        let end = entrance.frame(token, u32::from(files.ms()), |_| 250).expect("the final frame");
        assert_eq!(end.entering().first().map(|paint| paint.progress()), Some(100), "the end bypasses the ease");
    }

    #[test]
    fn cancel_settles_both_spans() {
        let mut entrance = Entrance::new();
        let toast = spec(AnimationSurface::Toast);
        let token = entrance.replace(items(&["new"]), items(&["old"]), &toast, Overlap::Together).expect("runs");
        entrance.cancel();
        assert!(!entrance.is_running());
        assert_eq!(entrance.frame(token, 0, linear), None);
    }
    #[test]
    fn after_exit_delays_the_entering_span_until_the_leaving_one_ends() {
        let surface = AnimationSurface::Files;
        let mut settings = AnimationSettings::default();
        settings.set(surface, AnimationValue::Enabled(true));
        settings.set(surface, AnimationValue::Exit(true));
        settings.set(surface, AnimationValue::Ms(100));
        settings.set(surface, AnimationValue::ExitMs(100));
        settings.set(surface, AnimationValue::Stagger(100));
        let spec = settings.spec(surface);

        let mut together = Entrance::new();
        let token = together.replace(items(&["a", "b"]), items(&["c", "d"]), &spec, Overlap::Together).expect("runs");
        let frame = together.frame(token, 100, linear).expect("a frame");
        assert_eq!(frame.entering().first().map(|paint| paint.progress()), Some(100));

        let mut after = Entrance::new();
        let token = after.replace(items(&["a", "b"]), items(&["c", "d"]), &spec, Overlap::AfterExit).expect("runs");
        let frame = after.frame(token, 100, linear).expect("a frame");
        assert!(frame.entering().iter().all(|paint| paint.progress() == 0), "the new document waits for the old one");
        // The leaving span staggers over 100 ms and ends at 200 ms.
        let frame = after.frame(token, 200, linear).expect("a frame");
        assert_eq!(frame.entering().first().map(|paint| paint.progress()), Some(0), "it starts exactly at the end");
        let frame = after.frame(token, 250, linear).expect("a frame");
        assert_eq!(frame.entering().first().map(|paint| paint.progress()), Some(50));
    }
}
