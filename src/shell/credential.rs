//! The pure credential gate: one prompt, one probe, explicit waiters.
//!
//! ## States
//!
//! [`CredentialState`] is `Idle`, `Checking { waiters }`,
//! `Prompting { waiters, attempts, error }`, or `Validating { waiters,
//! attempts }`. The gate owns one state value and `transition` is its only
//! mutator.
//!
//! ## Events
//!
//! `Need` queues a waiter and starts `Checking` from `Idle`; `Cached` grants a
//! hit, prompts on a miss, and `CachedFailed` denies a timeout or probe error;
//! `SubmitPassword` moves `Prompting` to `Validating`; `Validated` grants or
//! counts a failed attempt; `Cancel` and `Unavailable` wake every waiter denied.
//!
//! ## Invariants
//!
//! - At most one prompt and one child are active at a time.
//! - Every waiter resolves exactly once, including on cancel and missing sudo.
//! - A cached success never opens the prompt.
//! - Three failed validations deny the request with one stable error line.
//! - A password is not stored or routed by this domain type.

pub use crate::sudo::auth::{
    CredentialEffect, CredentialEvent, CredentialState, Grant, ProbeOutcome, Resolution, ValidateOutcome, Waiter,
};

/// The number of password attempts before a request is denied.
pub const MAX_ATTEMPTS: u32 = 3;

/// The one stable error line shown after a failed validation.
pub const AUTH_ERROR: &str = "Authentication failed";

/// The credential gate state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialGate {
    state: CredentialState,
    unavailable_reported: bool,
}

impl Default for CredentialGate {
    fn default() -> Self {
        Self::new()
    }
}

impl CredentialGate {
    /// Builds an idle gate.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: CredentialState::Idle, unavailable_reported: false }
    }

    /// The current state.
    #[must_use]
    pub const fn state(&self) -> &CredentialState {
        &self.state
    }

    /// The waiting requesters.
    #[must_use]
    pub fn waiters(&self) -> &[Waiter] {
        self.state.waiters()
    }

    /// The failed attempt count while prompting or validating.
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        match &self.state {
            CredentialState::Prompting { attempts, .. } | CredentialState::Validating { attempts, .. } => *attempts,
            CredentialState::Idle | CredentialState::Checking { .. } => 0,
        }
    }

    /// The prompt error line, when one is showing.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        match &self.state {
            CredentialState::Prompting { error, .. } => error.as_deref(),
            _ => None,
        }
    }

    /// Queues a waiter and starts the cached probe when idle.
    pub fn need(&mut self, waiter: Waiter) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::Need { waiter })
    }

    /// Reports the cached probe result.
    pub fn cached(&mut self, ok: bool) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::Cached { ok })
    }

    /// Reports a timed-out or failed cached probe.
    pub fn cached_failed(&mut self, outcome: ProbeOutcome) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::CachedFailed { outcome })
    }

    /// Submits the open password dialog.
    pub fn submit_password(&mut self) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::SubmitPassword)
    }

    /// Reports one validation result.
    pub fn validated(&mut self, ok: bool) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::Validated { ok })
    }

    /// Cancels the prompt and wakes every waiter denied.
    pub fn cancel(&mut self) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::Cancel)
    }

    /// Reports that sudo is unavailable and wakes every waiter denied.
    pub fn unavailable(&mut self) -> Vec<CredentialEffect> {
        self.transition(CredentialEvent::Unavailable)
    }

    /// Alias for [`Self::transition`].
    pub fn apply(&mut self, event: CredentialEvent) -> Vec<CredentialEffect> {
        self.transition(event)
    }

    /// Applies one event and returns the adapter effects in order.
    pub fn transition(&mut self, event: CredentialEvent) -> Vec<CredentialEffect> {
        match event {
            CredentialEvent::Need { waiter } => self.need_event(waiter),
            CredentialEvent::Cached { ok } => self.cached_event(ok),
            CredentialEvent::CachedFailed { outcome } => self.cached_failed_event(&outcome),
            CredentialEvent::SubmitPassword => self.submit_event(),
            CredentialEvent::Validated { ok } => self.validated_event(ok),
            CredentialEvent::Cancel => self.close_denied(),
            CredentialEvent::Unavailable => self.unavailable_event(),
        }
    }

    fn need_event(&mut self, waiter: Waiter) -> Vec<CredentialEffect> {
        match &mut self.state {
            CredentialState::Idle => {
                self.state = CredentialState::Checking { waiters: vec![waiter] };
                vec![CredentialEffect::StartProbe]
            }
            CredentialState::Checking { waiters }
            | CredentialState::Prompting { waiters, .. }
            | CredentialState::Validating { waiters, .. } => {
                if !waiters.contains(&waiter) {
                    waiters.push(waiter);
                }
                Vec::new()
            }
        }
    }

    fn cached_event(&mut self, ok: bool) -> Vec<CredentialEffect> {
        let CredentialState::Checking { waiters } = &self.state else {
            return Vec::new();
        };
        let waiters = waiters.clone();
        if ok {
            self.state = CredentialState::Idle;
            return resolve(waiters, Grant::Granted);
        }
        self.state = CredentialState::Prompting { waiters, attempts: 0, error: None };
        vec![CredentialEffect::ShowPrompt { attempts: 0, error: None }]
    }

    fn cached_failed_event(&mut self, outcome: &ProbeOutcome) -> Vec<CredentialEffect> {
        let CredentialState::Checking { waiters } = &self.state else {
            return Vec::new();
        };
        let waiters = waiters.clone();
        self.state = CredentialState::Idle;
        let mut effects = Vec::new();
        if matches!(outcome, ProbeOutcome::Unavailable) && !self.unavailable_reported {
            self.unavailable_reported = true;
            effects.push(CredentialEffect::ToastUnavailable);
        }
        effects.extend(resolve(waiters, Grant::Denied));
        effects
    }

    fn submit_event(&mut self) -> Vec<CredentialEffect> {
        let CredentialState::Prompting { waiters, attempts, .. } = &self.state else {
            return Vec::new();
        };
        let waiters = waiters.clone();
        let attempts = *attempts;
        self.state = CredentialState::Validating { waiters, attempts };
        vec![CredentialEffect::StartValidation]
    }

    fn validated_event(&mut self, ok: bool) -> Vec<CredentialEffect> {
        let CredentialState::Validating { waiters, attempts } = &self.state else {
            return Vec::new();
        };
        let waiters = waiters.clone();
        let mut attempts = *attempts;
        if ok {
            self.state = CredentialState::Idle;
            let mut effects = vec![CredentialEffect::HidePrompt];
            effects.extend(resolve(waiters, Grant::Granted));
            return effects;
        }
        attempts = attempts.saturating_add(1);
        if attempts < MAX_ATTEMPTS {
            self.state = CredentialState::Prompting { waiters, attempts, error: Some(AUTH_ERROR.to_owned()) };
            vec![CredentialEffect::UpdatePrompt { attempts, error: Some(AUTH_ERROR.to_owned()) }]
        } else {
            self.state = CredentialState::Idle;
            let mut effects = vec![CredentialEffect::HidePrompt];
            effects.extend(resolve(waiters, Grant::Denied));
            effects
        }
    }

    fn unavailable_event(&mut self) -> Vec<CredentialEffect> {
        let mut effects = self.close_denied();
        if !self.unavailable_reported && !effects.is_empty() {
            self.unavailable_reported = true;
            effects.insert(0, CredentialEffect::ToastUnavailable);
        }
        effects
    }

    fn close_denied(&mut self) -> Vec<CredentialEffect> {
        let CredentialState::Idle = &self.state else {
            let waiters = self.state.waiters().to_vec();
            let hide = matches!(self.state, CredentialState::Prompting { .. } | CredentialState::Validating { .. });
            self.state = CredentialState::Idle;
            let mut effects = Vec::new();
            if hide {
                effects.push(CredentialEffect::HidePrompt);
            }
            effects.extend(resolve(waiters, Grant::Denied));
            return effects;
        };
        Vec::new()
    }
}

fn resolve(waiters: Vec<Waiter>, result: Grant) -> Vec<CredentialEffect> {
    waiters.into_iter().map(|waiter| CredentialEffect::Resolve(Resolution { waiter, result })).collect()
}

#[cfg(test)]
mod tests {
    use super::{AUTH_ERROR, CredentialGate, CredentialState, Grant, MAX_ATTEMPTS, Resolution, Waiter};
    use crate::sudo::auth::{CredentialEffect, CredentialEvent};
    use std::path::PathBuf;

    fn waiter(name: &str) -> Waiter {
        Waiter::OpenDefault { path: PathBuf::from(name) }
    }

    fn resolved(effects: &[CredentialEffect]) -> Vec<(Waiter, Grant)> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                CredentialEffect::Resolve(Resolution { waiter, result }) => Some((waiter.clone(), *result)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_cached_hit_skips_the_prompt() {
        let mut gate = CredentialGate::new();
        assert_eq!(gate.need(waiter("a")), vec![CredentialEffect::StartProbe]);
        let effects = gate.cached(true);
        assert_eq!(resolved(&effects), vec![(waiter("a"), Grant::Granted)]);
        assert_eq!(gate.state(), &CredentialState::Idle);
        assert!(!effects.iter().any(|effect| matches!(effect, CredentialEffect::ShowPrompt { .. })));
    }

    #[test]
    fn a_cached_miss_opens_the_prompt_with_zero_attempts() {
        let mut gate = CredentialGate::new();
        let _ = gate.need(waiter("a"));
        let effects = gate.cached(false);
        assert_eq!(effects, vec![CredentialEffect::ShowPrompt { attempts: 0, error: None }]);
        assert_eq!(gate.attempts(), 0);
    }

    #[test]
    fn three_wrong_attempts_then_denial_with_one_stable_error() {
        let mut gate = CredentialGate::new();
        let _ = gate.need(waiter("a"));
        let _ = gate.cached(false);
        for attempt in 1..MAX_ATTEMPTS {
            assert_eq!(gate.submit_password(), vec![CredentialEffect::StartValidation]);
            let effects = gate.validated(false);
            assert_eq!(
                effects,
                vec![CredentialEffect::UpdatePrompt { attempts: attempt, error: Some(AUTH_ERROR.to_owned()) }]
            );
            assert_eq!(gate.error(), Some(AUTH_ERROR));
        }
        let _ = gate.submit_password();
        let effects = gate.validated(false);
        assert_eq!(effects[0], CredentialEffect::HidePrompt);
        assert_eq!(resolved(&effects), vec![(waiter("a"), Grant::Denied)]);
        assert_eq!(gate.state(), &CredentialState::Idle);
    }

    #[test]
    fn success_wakes_two_coalesced_waiters_once() {
        let mut gate = CredentialGate::new();
        let _ = gate.need(waiter("a"));
        assert_eq!(gate.need(waiter("b")), Vec::new());
        let _ = gate.cached(false);
        let _ = gate.submit_password();
        let effects = gate.validated(true);
        let got = resolved(&effects);
        assert_eq!(got.len(), 2);
        assert!(got.contains(&(waiter("a"), Grant::Granted)));
        assert!(got.contains(&(waiter("b"), Grant::Granted)));
        assert_eq!(gate.waiters().len(), 0);
    }

    #[test]
    fn cancel_and_missing_sudo_resolve_every_waiter() {
        for event in [CredentialEvent::Cancel, CredentialEvent::Unavailable] {
            let mut gate = CredentialGate::new();
            let _ = gate.need(waiter("a"));
            let _ = gate.need(waiter("b"));
            let _ = gate.cached(false);
            let effects = gate.transition(event);
            let got = resolved(&effects);
            assert_eq!(got.len(), 2, "both waiters resolve");
            assert!(got.iter().all(|(_, result)| *result == Grant::Denied));
            assert_eq!(gate.state(), &CredentialState::Idle);
        }
    }

    #[test]
    fn a_repeated_submit_is_ignored_while_validating() {
        let mut gate = CredentialGate::new();
        let _ = gate.need(waiter("a"));
        let _ = gate.cached(false);
        let _ = gate.submit_password();
        assert_eq!(gate.submit_password(), Vec::new());
    }

    #[test]
    fn a_timeout_probe_denies_without_a_prompt() {
        let mut gate = CredentialGate::new();
        let _ = gate.need(waiter("a"));
        let effects = gate.cached_failed(super::ProbeOutcome::TimedOut);
        assert_eq!(resolved(&effects), vec![(waiter("a"), Grant::Denied)]);
        assert!(effects.iter().all(|effect| !matches!(effect, CredentialEffect::ShowPrompt { .. })));
    }

    #[test]
    fn unavailable_toasts_once() {
        let mut gate = CredentialGate::new();
        let _ = gate.need(waiter("a"));
        let first = gate.unavailable();
        assert!(first.iter().any(|effect| matches!(effect, CredentialEffect::ToastUnavailable)));
        let _ = gate.need(waiter("b"));
        let second = gate.unavailable();
        assert!(!second.iter().any(|effect| matches!(effect, CredentialEffect::ToastUnavailable)));
    }
}
