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
//! - Expansion freezes the live remainder computed from the tracked deadline,
//!   never the original duration.

pub mod desktop;
pub mod model;
pub mod progress;
pub mod text;

pub use desktop::DesktopOutcome;
pub use model::{
    Effect, HoldReason, Level, Lifetime, Phase, ProgressControl, ProgressEvent, ProgressOutcome, ProgressStatus,
    ProgressUnit, Toast, ToastBody, ToastDraft, ToastId, ToastKind, ToastModel,
};
pub use progress::{ProgressSnapshot, ProgressStart, SimpleControl};

use crate::config::NotificationSettings;
use crate::config::notification::NotificationVerbosity;
use desktop::DesktopPolicyState;
use std::collections::HashMap;
use std::time::Instant;

/// The notification façade used by the shell.
#[derive(Debug)]
pub struct NotificationApi {
    model: ToastModel,
    desktop: DesktopPolicyState,
    settings: NotificationSettings,
    focused: bool,
    started: Instant,
    deadlines: HashMap<ToastId, u64>,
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
        apply_settings(&mut model, settings);
        Self {
            model,
            desktop: DesktopPolicyState::default(),
            settings,
            focused: true,
            started: Instant::now(),
            deadlines: HashMap::new(),
        }
    }

    /// The model projection.
    #[must_use]
    pub const fn model(&self) -> &ToastModel {
        &self.model
    }

    /// Replace the settings.
    pub fn set_settings(&mut self, settings: NotificationSettings) {
        self.settings = settings;
        apply_settings(&mut self.model, settings);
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

    /// Track the live expiry deadline for each returned model effect.
    fn recorded(&mut self, effects: Vec<Effect>) -> Vec<Effect> {
        let now = self.now_ms();
        for effect in &effects {
            match effect {
                Effect::ArmExpiry { id, after_ms, .. } => {
                    self.deadlines.insert(*id, now.saturating_add(*after_ms));
                }
                Effect::CancelExpiry(id) | Effect::Fade { id, .. } | Effect::Removed(id) => {
                    self.deadlines.remove(id);
                }
                Effect::Sync
                | Effect::CancelCollapse(_)
                | Effect::ArmCollapse { .. }
                | Effect::OverflowChanged
                | Effect::DesktopNotice { .. } => {}
            }
        }
        effects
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
    ///
    /// The verbosity filter runs first, so a hidden level is quiet in both the
    /// stack and the desktop channel. Progress starts do not pass here and are
    /// never hidden.
    pub fn push(&mut self, draft: ToastDraft, width: u16, height: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        if !admits(self.settings.verbosity(), draft.level) {
            return Vec::new();
        }
        let text =
            if draft.title.is_empty() { draft.message.clone() } else { format!("{}: {}", draft.title, draft.message) };
        match draft.level {
            Level::Error => crate::log::error("notify", &text),
            Level::Info | Level::Success => crate::log::debug("notify", &text),
        }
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
        self.recorded(effects)
    }

    /// Push one desktop-only notice.
    pub fn push_desktop(&mut self, outcome: DesktopOutcome, title: &str, message: &str) -> Vec<Effect> {
        self.desktop_effect(Some(outcome), title, message).into_iter().collect()
    }

    /// Add a hold reason.
    pub fn hold(&mut self, id: ToastId, reason: HoldReason, remaining_ms: u64) -> Vec<Effect> {
        let effects = self.model.hold(id, reason, remaining_ms);
        self.recorded(effects)
    }

    /// Remove a hold reason.
    pub fn release(&mut self, id: ToastId, reason: HoldReason) -> Vec<Effect> {
        let effects = self.model.release(id, reason);
        self.recorded(effects)
    }

    /// Expand or collapse one toast, freezing the live timer remainder.
    pub fn toggle_expand(&mut self, id: ToastId) -> Vec<Effect> {
        let now = self.now_ms();
        let remaining = self
            .deadlines
            .get(&id)
            .map_or_else(|| self.model.remaining_ms(id).unwrap_or(0), |deadline| deadline.saturating_sub(now));
        let effects = self.model.toggle_expand_at(id, remaining);
        self.recorded(effects)
    }

    /// Collapse one expanded toast.
    pub fn collapse(&mut self, id: ToastId, generation: u64) -> Vec<Effect> {
        let effects = self.model.collapse(id, Some(generation));
        self.recorded(effects)
    }

    /// Expire one timed toast.
    pub fn expire(&mut self, id: ToastId, generation: u64) -> Vec<Effect> {
        let effects = self.model.expire(id, generation);
        self.recorded(effects)
    }

    /// Dismiss one toast.
    pub fn dismiss(&mut self, id: ToastId) -> Vec<Effect> {
        let effects = self.model.dismiss(id);
        self.recorded(effects)
    }

    /// Dismiss every toast.
    pub fn dismiss_all(&mut self) -> Vec<Effect> {
        let effects = self.model.dismiss_all();
        self.recorded(effects)
    }

    /// Remove every toast immediately.
    pub fn clear(&mut self) -> Vec<Effect> {
        let effects = self.model.clear();
        self.recorded(effects)
    }

    /// Finish one fade.
    pub fn fade_finished(&mut self, id: ToastId, token: u64) -> Vec<Effect> {
        let effects = self.model.fade_finished(id, token);
        self.recorded(effects)
    }

    /// Re-wrap for a new viewport.
    pub fn relayout(&mut self, width: u16, height: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        let effects = self.model.relayout(width, height, measure);
        self.recorded(effects)
    }

    /// Set the card border chrome and re-wrap the stack.
    pub fn set_border(&mut self, border: u16, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        let effects = self.model.set_border(border, measure);
        self.recorded(effects)
    }

    /// Apply a terminal focus change.
    pub fn focus_changed(&mut self, focused: bool, remaining: &dyn Fn(ToastId) -> u64) -> Vec<Effect> {
        self.focused = focused;
        let effects = self.model.focus_changed(focused, remaining);
        self.recorded(effects)
    }

    /// Start one progress toast.
    pub fn progress_started(&mut self, start: ProgressStart<'_>) -> (ToastId, Vec<Effect>) {
        let (id, effects) = self.model.progress_started(start);
        (id, self.recorded(effects))
    }

    /// Apply one progress event.
    pub fn progress(&mut self, id: ToastId, event: ProgressEvent, measure: &dyn Fn(&str) -> u32) -> Vec<Effect> {
        let effects = self.model.progress(id, event, measure);
        self.recorded(effects)
    }
}

/// Copy every setting into the model.
fn apply_settings(model: &mut ToastModel, settings: NotificationSettings) {
    model.set_duration(u64::from(settings.duration().get()));
    model.set_animation(settings.animation());
    model.set_position(settings.position());
    model.set_show_icons(settings.show_icons());
    model.set_bar_style(settings.bar_style());
}

/// Whether one level survives the verbosity filter. Errors always do.
const fn admits(verbosity: NotificationVerbosity, level: Level) -> bool {
    match verbosity {
        NotificationVerbosity::All => true,
        NotificationVerbosity::Results => !matches!(level, Level::Info),
        NotificationVerbosity::Errors => matches!(level, Level::Error),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Effect, Level, NotificationApi, NotificationVerbosity, ProgressStart, ProgressUnit, SimpleControl, ToastDraft,
        ToastKind,
    };
    use crate::config::notification::{BarStyle, ToastPosition};
    use crate::config::{DesktopNoticePolicy, NotificationSettings};
    use crate::notify::model::plain_width;
    use std::sync::Arc;

    fn always_settings(verbosity: NotificationVerbosity) -> NotificationSettings {
        NotificationSettings::new(3000, DesktopNoticePolicy::Always, true).with_presentation(
            verbosity,
            ToastPosition::TopRight,
            BarStyle::Blocks,
            false,
        )
    }

    fn width(text: &str) -> u32 {
        plain_width(text)
    }

    #[test]
    fn verbosity_filters_the_toast_and_the_desktop_notice() {
        let mut api = NotificationApi::new(always_settings(NotificationVerbosity::Errors));
        let info = api.push(
            ToastDraft::sentence(Level::Info, "one").with_outcome(crate::notify::DesktopOutcome::Done),
            80,
            24,
            &width,
        );
        assert!(info.is_empty(), "info is hidden at errors");
        assert!(!api.is_visible());
        let error = api.push(
            ToastDraft::sentence(Level::Error, "two").with_outcome(crate::notify::DesktopOutcome::Failed),
            80,
            24,
            &width,
        );
        assert!(
            error.iter().any(|effect| matches!(effect, Effect::DesktopNotice { .. })),
            "the error reaches the desktop"
        );
        assert!(api.is_visible());

        let mut api = NotificationApi::new(always_settings(NotificationVerbosity::Results));
        assert_eq!(api.push(ToastDraft::sentence(Level::Info, "info"), 80, 24, &width), Vec::new());
        assert_ne!(api.push(ToastDraft::sentence(Level::Success, "ok"), 80, 24, &width), Vec::new());
        assert_ne!(api.push(ToastDraft::sentence(Level::Error, "bad"), 80, 24, &width), Vec::new());
    }

    #[test]
    fn a_progress_start_is_exempt_from_verbosity() {
        let mut api = NotificationApi::new(always_settings(NotificationVerbosity::Errors));
        let control: Arc<dyn super::ProgressControl> = Arc::new(SimpleControl::default());
        let (_, effects) = api.progress_started(ProgressStart {
            verb: "Copying".to_owned(),
            unit: ProgressUnit::Members,
            size_units: crate::config::SizeUnits::Compact,
            total: Some(3),
            control,
            width: 80,
            height: 24,
            measure: &width,
        });
        assert_ne!(effects, Vec::new());
        assert!(api.model().toasts().iter().any(|toast| matches!(toast.kind(), ToastKind::Progress { .. })));
    }
    #[test]
    fn expanding_a_toast_freezes_the_elapsed_remainder() {
        let mut api = NotificationApi::new(always_settings(NotificationVerbosity::All));
        let _ = api.push(ToastDraft::sentence(Level::Info, "word ".repeat(80)), 80, 24, &width);
        let id = api.model().toasts()[0].id();
        std::thread::sleep(std::time::Duration::from_millis(60));
        let expanded = api.toggle_expand(id);
        assert!(expanded.iter().any(|effect| matches!(effect, Effect::ArmCollapse { .. })));
        let collapsed = api.toggle_expand(id);
        let remaining = collapsed
            .iter()
            .find_map(|effect| match effect {
                Effect::ArmExpiry { after_ms, .. } => Some(*after_ms),
                _ => None,
            })
            .expect("collapse resumes the frozen remainder");
        assert!(remaining <= 2940, "the elapsed 60 ms is not restored: {remaining}");
        assert!(remaining > 0);
    }

    #[test]
    fn set_settings_carries_the_animation_toggle_to_the_model() {
        let mut api = NotificationApi::new(NotificationSettings::new(3000, DesktopNoticePolicy::Auto, true));
        assert!(api.model.animation(), "motion starts on");
        api.set_settings(NotificationSettings::new(3000, DesktopNoticePolicy::Auto, false));
        assert!(!api.model.animation(), "the notification setting reaches the toast model");
    }
}
