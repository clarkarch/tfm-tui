//! The default-manager boot-offer state and stamped transitions.
//!
//! ## States
//!
//! `Idle` has not started a check. `Checking { generation }` owns one live
//! check job. `Offering { generation }` has an open confirm dialog.
//! `Answering { generation }` owns one live answer job. `Settled` has
//! finished and cannot reopen for this boot.
//!
//! ## Events
//!
//! `StartDesktopOffer` starts one check. `DesktopChecked` either offers or
//! settles silently. `DesktopAnswer` starts one stamped answer job.
//! `DesktopDismissed` settles without recording. `DesktopAnswerSettled`
//! reports the stamped result only while its job is live.
//!
//! ## Invariants
//!
//! - A boot starts at most one check, and a check result settles only its own
//!   generation.
//! - A stale check or answer event never reopens the prompt or overwrites a
//!   newer state.
//! - Dismissal records nothing and starts no answer job.

use super::{ShellEffect, ShellState};
use crate::desktop::default_manager::PromptAnswerResult;

/// The runtime requests produced by desktop-offer transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesktopPromptRequest {
    /// Run the startup check for a stamped generation.
    Check {
        /// The check generation.
        generation: u64,
    },
    /// Open the confirm dialog for a stamped offer.
    Offer {
        /// The offer generation.
        generation: u64,
    },
    /// Run Yes or No for one stamped answer.
    Answer {
        /// The answer generation.
        generation: u64,
        /// Whether the user chose Yes.
        accepted: bool,
    },
}

/// The boot-offer lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DesktopPromptState {
    /// No boot check has started.
    Idle,
    /// One check is in flight.
    Checking {
        /// The check generation.
        generation: u64,
    },
    /// The confirm dialog is open.
    Offering {
        /// The offer generation.
        generation: u64,
    },
    /// One answer job is in flight.
    Answering {
        /// The answer generation.
        generation: u64,
    },
    /// This boot's prompt is finished.
    Settled,
}

impl ShellState {
    /// The live desktop prompt state.
    #[must_use]
    pub(crate) const fn desktop_prompt(&self) -> &DesktopPromptState {
        &self.desktop_prompt
    }

    fn next_desktop_generation(&mut self) -> u64 {
        self.desktop_generation = self.desktop_generation.wrapping_add(1);
        self.desktop_generation
    }

    pub(super) fn start_desktop_offer(&mut self) -> Vec<ShellEffect> {
        if self.desktop_prompt != DesktopPromptState::Idle {
            return Vec::new();
        }
        let generation = self.next_desktop_generation();
        self.desktop_prompt = DesktopPromptState::Checking { generation };
        vec![ShellEffect::DesktopRequest(DesktopPromptRequest::Check { generation })]
    }

    pub(super) fn desktop_checked(&mut self, generation: u64, offer: bool) -> Vec<ShellEffect> {
        let DesktopPromptState::Checking { generation: current } = self.desktop_prompt else {
            return Vec::new();
        };
        if current != generation {
            return Vec::new();
        }
        if offer {
            self.desktop_prompt = DesktopPromptState::Offering { generation };
            vec![ShellEffect::DesktopRequest(DesktopPromptRequest::Offer { generation })]
        } else {
            self.desktop_prompt = DesktopPromptState::Settled;
            Vec::new()
        }
    }

    pub(super) fn desktop_answer(&mut self, offer_generation: u64, accepted: bool) -> Vec<ShellEffect> {
        let DesktopPromptState::Offering { generation } = self.desktop_prompt else {
            return Vec::new();
        };
        if generation != offer_generation {
            return Vec::new();
        }
        let generation = self.next_desktop_generation();
        self.desktop_prompt = DesktopPromptState::Answering { generation };
        vec![ShellEffect::DesktopRequest(DesktopPromptRequest::Answer { generation, accepted })]
    }

    pub(super) fn desktop_dismissed(&mut self, generation: u64) -> Vec<ShellEffect> {
        if matches!(self.desktop_prompt, DesktopPromptState::Offering { generation: current } if current == generation)
        {
            self.desktop_prompt = DesktopPromptState::Settled;
        }
        Vec::new()
    }

    pub(super) fn desktop_answer_settled(&mut self, generation: u64, result: PromptAnswerResult) -> Vec<ShellEffect> {
        let DesktopPromptState::Answering { generation: current } = self.desktop_prompt else {
            return Vec::new();
        };
        if current != generation {
            return Vec::new();
        }
        self.desktop_prompt = DesktopPromptState::Settled;
        vec![ShellEffect::DesktopAnswer(result)]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty, reason = "tests assert transition effect lists are empty directly")]

    use super::{DesktopPromptRequest, DesktopPromptState};
    use crate::desktop::default_manager::{PromptAnswerResult, SetOutcome};
    use crate::shell::layout::ShellViewport;
    use crate::shell::state::{ShellEffect, ShellEvent, ShellState};

    fn state() -> ShellState {
        ShellState::new_with_settings(
            ShellViewport { width: 120, height: 24 },
            crate::config::UiSettings::default(),
            crate::config::SidebarSettings::default(),
            crate::icons::IconSettings::default(),
            crate::config::browser::BrowserSettings::default(),
            crate::config::BehaviorSettings::default(),
            crate::config::PreviewSettings::default(),
            crate::config::TerminalSettings::default(),
            crate::keys::config::KeyConfig::default(),
            crate::config::StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
            crate::config::AnimationSettings::default(),
            crate::config::FunSettings::default(),
        )
    }

    #[test]
    fn one_check_starts_and_a_stale_or_silent_result_does_not_reopen() {
        let mut state = state();
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Idle);
        let effects = state.transition(ShellEvent::StartDesktopOffer);
        assert_eq!(effects, vec![ShellEffect::DesktopRequest(DesktopPromptRequest::Check { generation: 1 })]);
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Checking { generation: 1 });
        assert!(state.transition(ShellEvent::StartDesktopOffer).is_empty());
        assert!(state.transition(ShellEvent::DesktopChecked { generation: 9, offer: true }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Checking { generation: 1 });
        let effects = state.transition(ShellEvent::DesktopChecked { generation: 1, offer: true });
        assert_eq!(effects, vec![ShellEffect::DesktopRequest(DesktopPromptRequest::Offer { generation: 1 })]);
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Offering { generation: 1 });
    }

    #[test]
    fn a_false_check_settles_silently_and_a_stale_result_cannot_reopen() {
        let mut state = state();
        state.transition(ShellEvent::StartDesktopOffer);
        assert!(state.transition(ShellEvent::DesktopChecked { generation: 1, offer: false }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Settled);
        assert!(state.transition(ShellEvent::DesktopChecked { generation: 1, offer: true }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Settled);
    }

    #[test]
    fn yes_and_no_start_stamped_answer_jobs_and_late_results_are_ignored() {
        let mut state = state();
        state.transition(ShellEvent::StartDesktopOffer);
        state.transition(ShellEvent::DesktopChecked { generation: 1, offer: true });
        let effects = state.transition(ShellEvent::DesktopAnswer { offer_generation: 1, accepted: true });
        assert_eq!(
            effects,
            vec![ShellEffect::DesktopRequest(DesktopPromptRequest::Answer { generation: 2, accepted: true })]
        );
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Answering { generation: 2 });
        let result = PromptAnswerResult::Accepted(Ok(SetOutcome {
            message: "tfm is now the default file manager".to_owned(),
            activator_warning: None,
        }));
        assert!(
            state.transition(ShellEvent::DesktopAnswerSettled { generation: 7, result: result.clone() }).is_empty()
        );
        let effects = state.transition(ShellEvent::DesktopAnswerSettled { generation: 2, result });
        assert_eq!(
            effects,
            vec![ShellEffect::DesktopAnswer(PromptAnswerResult::Accepted(Ok(SetOutcome {
                message: "tfm is now the default file manager".to_owned(),
                activator_warning: None,
            })))]
        );
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Settled);
    }

    #[test]
    fn dismissal_settles_without_starting_an_answer_job() {
        let mut state = state();
        state.transition(ShellEvent::StartDesktopOffer);
        state.transition(ShellEvent::DesktopChecked { generation: 1, offer: true });
        assert!(state.transition(ShellEvent::DesktopDismissed { generation: 9 }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Offering { generation: 1 });
        assert!(state.transition(ShellEvent::DesktopDismissed { generation: 1 }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Settled);
        assert!(state.transition(ShellEvent::DesktopAnswer { offer_generation: 1, accepted: false }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Settled);
    }

    #[test]
    fn an_answer_requires_the_offering_generation() {
        let mut state = state();
        state.transition(ShellEvent::StartDesktopOffer);
        state.transition(ShellEvent::DesktopChecked { generation: 1, offer: true });
        assert!(state.transition(ShellEvent::DesktopAnswer { offer_generation: 5, accepted: false }).is_empty());
        assert_eq!(state.desktop_prompt(), &DesktopPromptState::Offering { generation: 1 });
    }
}
