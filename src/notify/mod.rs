//! The single notification API and its pure model.
//!
//! ## States
//!
//! - `Level::{Info, Success, Error}` is the card severity.
//! - The `ToastModel` owns stack order, phases, lifetimes, holds, expansion,
//!   overflow, and progress.
//! - `NotificationApi` adds the desktop policy, the terminal focus state, and
//!   the identical-message cooldown.
//!
//! ## Events
//!
//! A push coalesces or inserts, enforces the cap, wraps the body, and arms the
//! clock. Hold, release, expand, collapse, expire, dismiss, fade completion,
//! relayout, and focus changes reach the model. Progress started, counted,
//! paused, resumed, and settled reach the progress entry.
//!
//! ## Invariants
//!
//! - Only this API decides a desktop notice; the model owns the stack.
//! - A cancel never sends a desktop notice.
//! - A desktop notice passes the policy and cooldown first.
//! - A new duration applies only to new toasts.
//! - The model revision changes on every visible change so the view only
//!   rebuilds what moved.

pub mod desktop;
pub mod model;
pub mod progress;

pub use desktop::DesktopOutcome;
pub use model::{
    Effect, HoldReason, Level, Lifetime, Phase, ProgressControl, ProgressEvent, ProgressOutcome, ProgressStatus,
    ProgressUnit, Toast, ToastBody, ToastDraft, ToastId, ToastKind, ToastModel,
};
pub use progress::{ProgressSnapshot, SimpleControl};

use crate::config::{DesktopNoticePolicy, NotificationSettings};
use desktop::DesktopPolicyState;
use std::time::Instant;

/// The notification façade used by the shell.
#[derive(Debug)]
pub struct NotificationApi {
    model: ToastModel,
    desktop: DesktopPolicyState,
    settings: NotificationSettings,
    focused: bool,
    started: Instant,
}

impl Default for NotificationApi {
    fn default() -> Self {
        Self::new(NotificationSettings::default())
    }
}

impl NotificationApi {
    /// Build the API with validated settings.
    #[must_use]
    pub fn new(settings: NotificationSettings) -> Self {
        let mut model = ToastModel::default();
        model.set_duration(u64::from(settings.duration().get()));
        model.set_animation(settings.animation());
        Self { model, desktop: DesktopPolicyState::default(), settings, focused: true, started: Instant::now() }
    }

    /// The model projection.
    #[must_use]
    pub const fn model(&self) -> &ToastModel {
        &self.model
    }

    /// Replace the settings.
    pub fn set_settings(&mut self, settings: NotificationSettings) {
        self.settings = settings;
        self.model.set_duration(u64::from(settings.duration().get()));
        self.model.set_animation(settings.animation());
    }

    /// The terminal focus state.
    #[must_use]
    pub const fn focused(&self) -> bool {
        self.focused
    }

    /// Replace the focus state.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.model.set_focused(focused);
    }

    /// Whether any toast is on screen.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        self.model.is_visible()
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn desktop_effect(&mut self, outcome: Option<DesktopOutcome>, title: &str, message: &str) -> Option<Effect> {
        let outcome = outcome?;
        if !self.desktop.admit(self.settings.desktop(), outcome, self.focused, message, self.now_ms()) {
            return None;
        }
        let title = if title.is_empty() { "tfm".to_owned() } else { title.to_owned() };
        Some(Effect::DesktopNotice { title, message: message.to_owned() })
    }

    /// Push one draft. Durations apply to the new toast only.
    pub fn push(&mut self, draft: ToastDraft, width: u16, height: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        let desktop = self.desktop_effect(draft.outcome, &draft.title, &draft.message);
        let message = draft.message.clone();
        let mut effects = self.model.push(draft, width, height, measure);
        // The desktop body omits a long wrapped path's line breaks.
        if let Some(effect) = desktop {
            let effect = match effect {
                Effect::DesktopNotice { title, .. } => Effect::DesktopNotice { title, message },
                other => other,
            };
            effects.push(effect);
        }
        effects
    }

    /// Push one desktop-only notice.
    pub fn push_desktop(&mut self, outcome: DesktopOutcome, title: &str, message: &str) -> Vec<Effect> {
        self.desktop_effect(Some(outcome), title, message).into_iter().collect()
    }

    /// Add a hold reason.
    pub fn hold(&mut self, id: ToastId, reason: HoldReason, remaining_ms: u64) -> Vec<Effect> {
        self.model.hold(id, reason, remaining_ms)
    }

    /// Remove a hold reason.
    pub fn release(&mut self, id: ToastId, reason: HoldReason) -> Vec<Effect> {
        self.model.release(id, reason)
    }

    /// Expand or collapse one toast.
    pub fn toggle_expand(&mut self, id: ToastId) -> Vec<Effect> {
        self.model.toggle_expand(id)
    }

    /// Collapse one expanded toast.
    pub fn collapse(&mut self, id: ToastId, generation: u64) -> Vec<Effect> {
        self.model.collapse(id, Some(generation))
    }

    /// Expire one timed toast.
    pub fn expire(&mut self, id: ToastId, generation: u64) -> Vec<Effect> {
        self.model.expire(id, generation)
    }

    /// Dismiss one toast.
    pub fn dismiss(&mut self, id: ToastId) -> Vec<Effect> {
        self.model.dismiss(id)
    }

    /// Dismiss every toast.
    pub fn dismiss_all(&mut self) -> Vec<Effect> {
        self.model.dismiss_all()
    }

    /// Remove every toast immediately.
    pub fn clear(&mut self) -> Vec<Effect> {
        self.model.clear()
    }

    /// Finish one fade.
    pub fn fade_finished(&mut self, id: ToastId, token: u64) -> Vec<Effect> {
        self.model.fade_finished(id, token)
    }

    /// Re-wrap for a new viewport.
    pub fn relayout(&mut self, width: u16, height: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        self.model.relayout(width, height, measure)
    }

    /// Apply a terminal focus change.
    pub fn focus_changed(&mut self, focused: bool, remaining: &dyn Fn(ToastId) -> u64) -> Vec<Effect> {
        self.focused = focused;
        self.model.focus_changed(focused, remaining)
    }

    /// The current desktop policy.
    #[must_use]
    pub const fn desktop_policy(&self) -> DesktopNoticePolicy {
        self.settings.desktop()
    }

    /// Start one progress toast.
    #[allow(clippy::too_many_arguments, reason = "one start carries its labels, counter, control, and viewport")]
    pub fn progress_started(
        &mut self,
        verb: impl Into<String>,
        unit: ProgressUnit,
        total: Option<u64>,
        control: std::sync::Arc<dyn ProgressControl>,
        width: u16,
        height: u16,
        measure: &dyn Fn(&str) -> u32,
    ) -> (ToastId, Vec<Effect>) {
        self.model.progress_started(verb, unit, total, control, width, height, measure)
    }

    /// Apply one progress event.
    pub fn progress(&mut self, id: ToastId, event: ProgressEvent, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        self.model.progress(id, event, measure)
    }
}
