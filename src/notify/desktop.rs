//! The pure desktop-notice policy and its cooldown.
//!
//! ## States
//!
//! - `DesktopOutcome::Done` and `DesktopOutcome::Failed` may send.
//! - `DesktopOutcome::Cancelled` never sends.
//! - The policy decides whether the focused state still allows a send.
//!
//! ## Invariants
//!
//! - `Auto` sends only while unfocused.
//! - `Always` sends while focused too.
//! - `Off` never sends.
//! - An identical message inside the 5 s cooldown sends once.

use crate::config::DesktopNoticePolicy;

/// The cooldown between identical desktop messages.
pub const DESKTOP_COOLDOWN_MS: u64 = 5_000;

/// How an operation ended for desktop-policy purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopOutcome {
    /// A completed operation.
    Done,
    /// A failed operation.
    Failed,
    /// A cancelled operation.
    Cancelled,
}

/// The desktop policy plus its identical-message cooldown.
#[derive(Debug, Default)]
pub struct DesktopPolicyState {
    last_message: Option<String>,
    last_ms: u64,
}

impl DesktopPolicyState {
    /// Whether a notice should send now, and record it.
    pub fn admit(
        &mut self,
        policy: DesktopNoticePolicy,
        outcome: DesktopOutcome,
        focused: bool,
        message: &str,
        now_ms: u64,
    ) -> bool {
        if !should_send(policy, outcome, focused) {
            return false;
        }
        if self.last_message.as_deref() == Some(message) && now_ms.saturating_sub(self.last_ms) < DESKTOP_COOLDOWN_MS {
            return false;
        }
        self.last_message = Some(message.to_owned());
        self.last_ms = now_ms;
        true
    }

    /// Forget the cooldown.
    pub fn reset(&mut self) {
        self.last_message = None;
        self.last_ms = 0;
    }
}

/// Whether the policy allows one send.
#[must_use]
pub fn should_send(policy: DesktopNoticePolicy, outcome: DesktopOutcome, focused: bool) -> bool {
    if outcome == DesktopOutcome::Cancelled {
        return false;
    }
    match policy {
        DesktopNoticePolicy::Auto => !focused,
        DesktopNoticePolicy::Always => true,
        DesktopNoticePolicy::Off => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{DESKTOP_COOLDOWN_MS, DesktopOutcome, DesktopPolicyState, should_send};
    use crate::config::DesktopNoticePolicy;

    #[test]
    fn the_policy_matrix_is_exact() {
        for policy in [DesktopNoticePolicy::Auto, DesktopNoticePolicy::Always, DesktopNoticePolicy::Off] {
            assert!(!should_send(policy, DesktopOutcome::Cancelled, false), "a cancel never sends");
            for outcome in [DesktopOutcome::Done, DesktopOutcome::Failed] {
                let expected = match policy {
                    DesktopNoticePolicy::Always => true,
                    DesktopNoticePolicy::Auto | DesktopNoticePolicy::Off => false,
                };
                assert_eq!(should_send(policy, outcome, true), expected, "{policy:?} while focused");
                let expected = match policy {
                    DesktopNoticePolicy::Auto | DesktopNoticePolicy::Always => true,
                    DesktopNoticePolicy::Off => false,
                };
                assert_eq!(should_send(policy, outcome, false), expected, "{policy:?} while unfocused");
            }
        }
    }

    #[test]
    fn an_identical_message_cools_down_for_five_seconds() {
        let mut state = DesktopPolicyState::default();
        let policy = DesktopNoticePolicy::Always;
        assert!(state.admit(policy, DesktopOutcome::Failed, true, "Copy failed", 1_000));
        assert!(!state.admit(policy, DesktopOutcome::Failed, true, "Copy failed", 2_000));
        assert!(state.admit(policy, DesktopOutcome::Failed, true, "Move failed", 2_000));
        assert!(state.admit(policy, DesktopOutcome::Failed, true, "Copy failed", 1_000 + DESKTOP_COOLDOWN_MS));
        state.reset();
        assert!(state.admit(policy, DesktopOutcome::Failed, true, "Copy failed", 1_010), "reset drops the cooldown");
    }
}
