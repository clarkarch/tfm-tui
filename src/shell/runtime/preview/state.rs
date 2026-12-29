//! The preview state machine: target, generation, timers, and mounted identity.
//!
//! ## States
//!
//! A target is `None`, one folder, or one file. A read is `Idle`, `Debounced`
//! (the debounce timer is armed), or `Pending` (the read is enqueued and the
//! loading timer is armed). The debounce and loading timers never coexist.
//!
//! ## Events
//!
//! `set_target` adopts a target, `revalidate` bumps the generation for the
//! same target, `accept` takes one settle, `cancel_timers` stops both timers,
//! and `loading_is_current` gates the delayed indicator.
//!
//! ## Invariants
//!
//! - Only the newest generation may mount.
//! - A target change or revalidation bumps the generation and retires the old
//!   cancel flag and thumbnail.
//! - The loading indicator is current only for the live generation and a
//!   non-`None` target.

use super::{Mounted, PreviewJob, Settle};
use crate::preview::{ContentKey, PreviewOutcome, PreviewTarget};
use crate::work::WorkPool;
use opentui::app::TimerId;
use opentui::prelude::App;
#[cfg(test)]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The preview pane's live state.
pub(in crate::shell::runtime) struct PreviewState {
    pub(super) target: PreviewTarget,
    pub(super) generation: u64,
    pub(in crate::shell::runtime) debounce_timer: Option<TimerId>,
    pub(in crate::shell::runtime) loading_timer: Option<TimerId>,
    pub(super) pool: Option<Arc<WorkPool<PreviewJob>>>,
    pub(super) mounted: Option<Mounted>,
    pub(super) content: Option<(ContentKey, crate::preview::PreviewContent)>,
    pub(super) thumbnail: Option<crate::thumbs::ThumbnailKey>,
    /// The last mounted preview raster, kept while the cache may be off or
    /// evicted so a remount never loses the pixels.
    pub(super) thumbnail_pixels: Option<Arc<crate::thumbs::ThumbnailPixels>>,
    /// The cancel flag of the current target, replaced on every target change.
    pub(in crate::shell::runtime) cancel: Option<Arc<AtomicBool>>,
    pub(super) cells: (u16, u16),
    /// The header rows the last paint actually reserved.
    pub(super) header_rows: Option<u16>,
}

impl PreviewState {
    pub(in crate::shell::runtime) const fn new() -> Self {
        Self {
            target: PreviewTarget::None,
            generation: 0,
            debounce_timer: None,
            loading_timer: None,
            pool: None,
            mounted: None,
            content: None,
            thumbnail: None,
            thumbnail_pixels: None,
            cancel: None,
            cells: (0, 0),
            header_rows: None,
        }
    }

    /// Whether one generation is the current one.
    pub(super) const fn accepts(&self, generation: u64) -> bool {
        generation == self.generation
    }

    /// Whether a delayed loading indicator may mount for one generation.
    ///
    /// A stale generation or a target that resolved to nothing is dropped.
    pub(super) fn loading_is_current(&self, generation: u64) -> bool {
        self.accepts(generation) && self.target.path().is_some()
    }

    /// The current generation, for a mounted runtime test.
    #[cfg(test)]
    pub(in crate::shell::runtime) const fn generation(&self) -> u64 {
        self.generation
    }

    /// The target the shared preview currently follows, for a mounted test.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn target_path(&self) -> Option<&Path> {
        self.target.path()
    }

    /// The newest read's key, for a mounted runtime test.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn content_key(&self) -> Option<&ContentKey> {
        self.content.as_ref().map(|(key, _)| key)
    }

    /// Accept one settle: stamp the cache and decide whether to mount.
    pub(super) fn accept(&mut self, outcome: &PreviewOutcome) -> Settle {
        if !self.accepts(outcome.generation) {
            return Settle::Stale;
        }
        let same = self.mounted.as_ref().is_some_and(|mounted| mounted.key() == &outcome.key);
        self.content = Some((outcome.key.clone(), outcome.content.clone()));
        if same { Settle::SameKey } else { Settle::Mount }
    }

    /// Adopt one target, reporting whether it changed.
    pub(super) fn set_target(&mut self, target: PreviewTarget) -> bool {
        if self.target == target {
            return false;
        }
        self.target = target;
        self.retire_generation();
        true
    }

    /// Advance to a fresh generation for the same target, retiring the old
    /// cancellation flag, decode slot, and thumbnail.
    pub(super) fn revalidate(&mut self) {
        self.retire_generation();
    }

    fn retire_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.thumbnail = None;
        self.thumbnail_pixels = None;
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.cancel = Some(Arc::new(AtomicBool::new(false)));
    }

    /// Take and cancel both timers.
    ///
    /// A target change retires a pending debounce and a pending loading
    /// indicator together; a current settle retires the loading indicator.
    pub(super) fn cancel_timers(&mut self, app: &App) {
        if let Some(timer) = self.debounce_timer.take() {
            app.cancel_timer(timer);
        }
        if let Some(timer) = self.loading_timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Stop every timer, cancel the live read, and detach the worker.
    ///
    /// The read may be blocked in an uncancellable syscall, so quit never
    /// joins it; the cancelled generation drops any late settle.
    pub(in crate::shell::runtime) fn shutdown(&mut self, app: &App) {
        self.cancel_timers(app);
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(mut pool) = self.pool.take()
            && let Some(pool) = Arc::get_mut(&mut pool)
        {
            pool.detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PreviewState;
    use crate::preview::{ContentKey, PreviewContent, PreviewOutcome, PreviewTarget};
    use crate::shell::runtime::preview::{Mounted, Settle};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    fn key(name: &str) -> ContentKey {
        ContentKey::new(PathBuf::from(name), Some(Duration::from_secs(1)), 10, 64)
    }

    fn outcome(generation: u64, key: ContentKey) -> PreviewOutcome {
        PreviewOutcome { generation, key, content: PreviewContent::Binary }
    }

    #[test]
    fn a_stale_settle_is_dropped_and_a_same_key_settle_does_not_remount() {
        let mut state = PreviewState::new();
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))));
        assert_eq!(state.generation, 1);
        assert!(!state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))), "the same target schedules nothing");
        let first = key("a.txt");
        assert_eq!(state.accept(&outcome(0, first.clone())), Settle::Stale, "an old generation never mounts");
        assert_eq!(state.accept(&outcome(1, first.clone())), Settle::Mount);
        state.mounted = Some(Mounted::Text(first.clone()));
        assert_eq!(state.accept(&outcome(1, first.clone())), Settle::SameKey);
        assert_eq!(state.accept(&outcome(1, key("b.txt"))), Settle::Mount);
        assert_eq!(
            state.content.as_ref().map(|(key, _)| key.clone()),
            Some(key("b.txt")),
            "the cache holds the newest read"
        );
    }

    #[test]
    fn a_target_change_bumps_the_generation_and_clears_the_thumbnail() {
        let mut state = PreviewState::new();
        state.thumbnail = Some(crate::thumbs::ThumbnailKey::new(
            PathBuf::from("a.png"),
            None,
            10,
            crate::thumbs::ThumbnailBox::clamped(2, 2),
            crate::thumbs::ThumbnailKind::Image,
        ));
        state.thumbnail_pixels =
            Some(Arc::new(crate::thumbs::ThumbnailPixels::from_rgba(1, 1, vec![1, 2, 3, 255]).expect("valid pixels")));
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("b.png"))));
        assert!(state.thumbnail.is_none(), "a pending image owner is cleared");
        assert!(state.thumbnail_pixels.is_none(), "the remount pixels are cleared with the target");
        assert_eq!(state.generation, 1);
    }

    #[test]
    fn a_revalidation_bumps_the_generation_and_clears_the_preview_raster() {
        let mut state = PreviewState::new();
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("a.png"))));
        state.thumbnail_pixels =
            Some(Arc::new(crate::thumbs::ThumbnailPixels::from_rgba(1, 1, vec![1, 2, 3, 255]).expect("valid pixels")));
        state.revalidate();
        assert_eq!(state.generation, 2);
        assert!(state.thumbnail_pixels.is_none());
        assert!(state.target_path() == Some(Path::new("a.png")), "revalidation keeps the same target");
    }

    #[test]
    fn a_target_change_retires_the_old_cancel_flag_and_an_unchanged_target_keeps_it() {
        let mut state = PreviewState::new();
        assert!(state.cancel.is_none(), "no target installs no flag");
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))));
        let first = state.cancel.clone().expect("a target installs one flag");
        assert!(!first.load(Ordering::Relaxed), "the fresh flag is unset");
        assert!(!state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))), "the same target changes nothing");
        assert!(
            Arc::ptr_eq(&first, state.cancel.as_ref().expect("the flag stays")),
            "an unchanged target keeps the same flag"
        );
        assert!(!first.load(Ordering::Relaxed), "an unchanged target never sets it");
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("b.txt"))));
        assert!(first.load(Ordering::Relaxed), "a real change sets the old flag");
        let second = state.cancel.clone().expect("a fresh flag replaces it");
        assert!(!Arc::ptr_eq(&first, &second), "the replacement is a distinct flag");
        assert!(!second.load(Ordering::Relaxed), "the replacement starts unset");
    }

    #[test]
    fn loading_is_current_only_for_the_live_generation_and_a_real_target() {
        let mut state = PreviewState::new();
        assert!(!state.loading_is_current(0), "no target means no loading indicator");
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))));
        assert!(state.loading_is_current(1), "the current generation with a target may mount");
        assert!(!state.loading_is_current(0), "an older generation is dropped");
        assert!(state.set_target(PreviewTarget::None));
        assert!(!state.loading_is_current(2), "a None target is dropped even when current");
    }
}
