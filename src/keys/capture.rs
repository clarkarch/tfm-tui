//! Pure key-capture state machine.
//!
//! ## States
//!
//! - `Idle` waits for a capture to begin.
//! - `Capturing` waits for one key press for one action.
//! - `Rejected` keeps the capture open on the same action after a press the
//!   keymap could not parse, holding the engine message.
//! - `Conflict` holds a pressed key already owned by another action.
//!
//! ## Events
//!
//! `Begin` starts a capture, `Pressed` records a validated key with its
//! current occupant, `Rejected` keeps the capture open with a parse message,
//! `KeepBoth` and `Swap` resolve a conflict, and `Cancel` abandons the
//! capture without changes.
//!
//! ## Invariants
//!
//! - One capture is active at a time; `Begin` replaces any previous one.
//! - A key owned by the captured action itself binds without a conflict.
//! - `Capturing` and `Rejected` behave alike for a new press: the press
//!   either binds, opens a conflict, or replaces the rejection message, so a
//!   retry never needs a separate begin.
//! - Only a conflict can produce `Swap` or `KeepBoth` effects.
//! - `Cancel` and a completed bind return to `Idle` without side effects.

use super::action::Action;

/// The current capture state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureState {
    /// No capture is active.
    Idle,
    /// Waiting for one key press.
    Capturing {
        /// The action being rebound.
        action: Action,
    },
    /// The last press could not be parsed; the capture stays open.
    Rejected {
        /// The action being rebound.
        action: Action,
        /// The engine's parse error.
        message: String,
    },
    /// The pressed key already belongs to another action.
    Conflict {
        /// The action being rebound.
        action: Action,
        /// The pressed shortcut.
        shortcut: String,
        /// The current owner of that shortcut.
        occupant: Action,
    },
}

/// An event that may change capture state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    /// Start capturing for one action.
    Begin(Action),
    /// A validated shortcut was pressed.
    Pressed {
        /// The parsed shortcut text.
        shortcut: String,
        /// The action that currently owns it.
        occupant: Option<Action>,
    },
    /// A press that the keymap could not parse.
    Rejected {
        /// The engine's parse error.
        message: String,
    },
    /// Keep both bindings.
    KeepBoth,
    /// Swap the shortcut away from its current owner.
    Swap,
    /// Cancel capture without changes.
    Cancel,
}

/// An effect the caller applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEffect {
    /// Nothing to do.
    None,
    /// Apply one validated binding.
    Binding {
        /// The action to bind.
        action: Action,
        /// The new shortcut list.
        shortcuts: Vec<String>,
    },
    /// Remove a shortcut from an action before rebinding it.
    Swap {
        /// The action that loses the shortcut.
        occupant: Action,
        /// The shortcut to remove.
        shortcut: String,
        /// The action that gains the shortcut.
        action: Action,
    },
}

/// Apply one capture event and return the effect.
#[must_use]
pub fn transition(state: &mut CaptureState, event: CaptureEvent) -> CaptureEffect {
    match event {
        CaptureEvent::Begin(action) => {
            *state = CaptureState::Capturing { action };
            CaptureEffect::None
        }
        CaptureEvent::Pressed { shortcut, occupant } => match state.clone() {
            CaptureState::Capturing { action } | CaptureState::Rejected { action, .. } => match occupant {
                Some(owner) if owner != action => {
                    *state = CaptureState::Conflict { action, shortcut, occupant: owner };
                    CaptureEffect::None
                }
                _ => {
                    *state = CaptureState::Idle;
                    CaptureEffect::Binding { action, shortcuts: vec![shortcut] }
                }
            },
            CaptureState::Idle | CaptureState::Conflict { .. } => CaptureEffect::None,
        },
        CaptureEvent::Rejected { message } => {
            if let CaptureState::Capturing { action } | CaptureState::Rejected { action, .. } = state.clone() {
                *state = CaptureState::Rejected { action, message };
            }
            CaptureEffect::None
        }
        CaptureEvent::KeepBoth => match state.clone() {
            CaptureState::Conflict { action, shortcut, .. } => {
                *state = CaptureState::Idle;
                CaptureEffect::Binding { action, shortcuts: vec![shortcut] }
            }
            _ => CaptureEffect::None,
        },
        CaptureEvent::Swap => match state.clone() {
            CaptureState::Conflict { action, shortcut, occupant } => {
                *state = CaptureState::Idle;
                CaptureEffect::Swap { occupant, shortcut, action }
            }
            _ => CaptureEffect::None,
        },
        CaptureEvent::Cancel => {
            *state = CaptureState::Idle;
            CaptureEffect::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureEffect, CaptureEvent, CaptureState, transition};
    use crate::keys::action::Action;

    #[test]
    fn one_capture_is_active_at_a_time() {
        let mut state = CaptureState::Idle;
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Copy));
        assert_eq!(state, CaptureState::Capturing { action: Action::Copy });
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Paste));
        assert_eq!(state, CaptureState::Capturing { action: Action::Paste });
    }

    #[test]
    fn a_key_owned_by_the_captured_action_binds_without_conflict() {
        let mut state = CaptureState::Idle;
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Copy));
        let effect = transition(
            &mut state,
            CaptureEvent::Pressed { shortcut: "ctrl+c".to_owned(), occupant: Some(Action::Copy) },
        );
        assert_eq!(effect, CaptureEffect::Binding { action: Action::Copy, shortcuts: vec!["ctrl+c".to_owned()] });
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn an_unowned_shortcut_binds_immediately() {
        let mut state = CaptureState::Idle;
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Copy));
        let effect =
            transition(&mut state, CaptureEvent::Pressed { shortcut: "ctrl+alt+c".to_owned(), occupant: None });
        assert_eq!(effect, CaptureEffect::Binding { action: Action::Copy, shortcuts: vec!["ctrl+alt+c".to_owned()] });
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn keep_both_binds_only_the_captured_action() {
        let mut state = CaptureState::Idle;
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Paste));
        let _ = transition(
            &mut state,
            CaptureEvent::Pressed { shortcut: "ctrl+c".to_owned(), occupant: Some(Action::Copy) },
        );
        let effect = transition(&mut state, CaptureEvent::KeepBoth);
        assert_eq!(effect, CaptureEffect::Binding { action: Action::Paste, shortcuts: vec!["ctrl+c".to_owned()] });
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn keep_both_and_swap_do_nothing_outside_a_conflict() {
        let mut state = CaptureState::Idle;
        assert_eq!(transition(&mut state, CaptureEvent::KeepBoth), CaptureEffect::None);
        assert_eq!(transition(&mut state, CaptureEvent::Swap), CaptureEffect::None);
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Copy));
        assert_eq!(transition(&mut state, CaptureEvent::KeepBoth), CaptureEffect::None);
        assert_eq!(state, CaptureState::Capturing { action: Action::Copy });
    }

    #[test]
    fn a_conflict_names_the_occupant() {
        let mut state = CaptureState::Idle;
        let _ = transition(&mut state, CaptureEvent::Begin(Action::Paste));
        let effect = transition(
            &mut state,
            CaptureEvent::Pressed { shortcut: "ctrl+c".to_owned(), occupant: Some(Action::Copy) },
        );
        assert_eq!(effect, CaptureEffect::None);
        assert_eq!(
            state,
            CaptureState::Conflict { action: Action::Paste, shortcut: "ctrl+c".to_owned(), occupant: Action::Copy }
        );
    }

    #[test]
    fn swap_removes_the_occupant_binding() {
        let mut state =
            CaptureState::Conflict { action: Action::Paste, shortcut: "ctrl+c".to_owned(), occupant: Action::Copy };
        let effect = transition(&mut state, CaptureEvent::Swap);
        assert_eq!(
            effect,
            CaptureEffect::Swap { occupant: Action::Copy, shortcut: "ctrl+c".to_owned(), action: Action::Paste }
        );
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn cancel_keeps_every_binding() {
        let mut state = CaptureState::Capturing { action: Action::Copy };
        assert_eq!(transition(&mut state, CaptureEvent::Cancel), CaptureEffect::None);
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn a_rejected_press_keeps_the_capture_open_with_the_message() {
        let mut state = CaptureState::Capturing { action: Action::Copy };
        let effect = transition(&mut state, CaptureEvent::Rejected { message: "Invalid key".to_owned() });
        assert_eq!(effect, CaptureEffect::None);
        assert_eq!(state, CaptureState::Rejected { action: Action::Copy, message: "Invalid key".to_owned() });
    }

    #[test]
    fn a_retry_after_a_rejection_binds() {
        let mut state = CaptureState::Rejected { action: Action::Copy, message: "Invalid key".to_owned() };
        let effect = transition(&mut state, CaptureEvent::Pressed { shortcut: "ctrl+c".to_owned(), occupant: None });
        assert_eq!(effect, CaptureEffect::Binding { action: Action::Copy, shortcuts: vec!["ctrl+c".to_owned()] });
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn a_retry_after_a_rejection_can_reject_again_with_the_new_message() {
        let mut state = CaptureState::Rejected { action: Action::Copy, message: "first".to_owned() };
        let effect = transition(&mut state, CaptureEvent::Rejected { message: "second".to_owned() });
        assert_eq!(effect, CaptureEffect::None);
        assert_eq!(state, CaptureState::Rejected { action: Action::Copy, message: "second".to_owned() });
    }

    #[test]
    fn escape_cancels_a_rejected_capture() {
        let mut state = CaptureState::Rejected { action: Action::Copy, message: "Invalid key".to_owned() };
        assert_eq!(transition(&mut state, CaptureEvent::Cancel), CaptureEffect::None);
        assert_eq!(state, CaptureState::Idle);
    }

    #[test]
    fn a_retry_after_a_rejection_still_reaches_conflict() {
        let mut state = CaptureState::Rejected { action: Action::Paste, message: "Invalid key".to_owned() };
        let effect = transition(
            &mut state,
            CaptureEvent::Pressed { shortcut: "ctrl+c".to_owned(), occupant: Some(Action::Copy) },
        );
        assert_eq!(effect, CaptureEffect::None);
        assert_eq!(
            state,
            CaptureState::Conflict { action: Action::Paste, shortcut: "ctrl+c".to_owned(), occupant: Action::Copy }
        );
    }

    #[test]
    fn a_rejection_outside_a_capture_does_nothing() {
        for mut state in [
            CaptureState::Idle,
            CaptureState::Conflict { action: Action::Paste, shortcut: "ctrl+c".to_owned(), occupant: Action::Copy },
        ] {
            let before = state.clone();
            assert_eq!(transition(&mut state, CaptureEvent::Rejected { message: "x".to_owned() }), CaptureEffect::None);
            assert_eq!(state, before);
        }
    }
}
