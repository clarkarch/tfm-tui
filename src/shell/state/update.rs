//! Update row transitions and generation advancement.
//!
//! ## States
//!
//! [`crate::update::UpdateStatus`] is the one update state owned by
//! [`ShellState`].
//!
//! ## Events
//!
//! Activating the About update row starts a check or asks to confirm an
//! available release. `InstallUpdate` starts the install after confirmation.
//! `UpdateChecked` and `UpdateInstalled` settle a stamped generation.
//!
//! ## Invariants
//!
//! - At most one check or install is in flight; duplicate activations while
//!   checking or installing produce no request and do not advance the token.
//! - A stale generation never settles.
//! - An install starts only from `Available` for the same latest release.
//! - Invalid check results are `Unknown`, never `Current`.

use super::{ShellEffect, ShellState};
use crate::update::{CheckOutcome, UpdateRequest, UpdateStatus, Version, current_version};

impl ShellState {
    /// The live update row state.
    #[must_use]
    pub(crate) fn update_status(&self) -> &UpdateStatus {
        &self.update
    }

    fn next_update_generation(&mut self) -> u64 {
        self.update_generation = self.update_generation.wrapping_add(1);
        self.update_generation
    }

    /// Activate the About Update row.
    pub(super) fn activate_update_row(&mut self) -> Vec<ShellEffect> {
        match self.update.clone() {
            UpdateStatus::Idle | UpdateStatus::Current { .. } | UpdateStatus::Unknown => self.start_update_check(),
            UpdateStatus::Available { latest } => {
                vec![ShellEffect::UpdateRequest(UpdateRequest::Confirm { latest })]
            }
            UpdateStatus::Checking { .. } | UpdateStatus::Installing { .. } => Vec::new(),
        }
    }

    fn start_update_check(&mut self) -> Vec<ShellEffect> {
        if !self.update.is_actionable() {
            return Vec::new();
        }
        let generation = self.next_update_generation();
        self.update = UpdateStatus::Checking { generation };
        vec![ShellEffect::MenuChanged, ShellEffect::UpdateRequest(UpdateRequest::Check { generation })]
    }

    /// Settle one stamped check result.
    pub(super) fn update_checked(&mut self, generation: u64, outcome: CheckOutcome) -> Vec<ShellEffect> {
        let UpdateStatus::Checking { generation: current } = self.update else {
            return Vec::new();
        };
        if current != generation {
            return Vec::new();
        }
        self.update = match outcome {
            CheckOutcome::Latest(latest) => {
                let running = current_version();
                if latest > running {
                    UpdateStatus::Available { latest }
                } else {
                    UpdateStatus::Current { version: running }
                }
            }
            CheckOutcome::Unknown => UpdateStatus::Unknown,
        };
        vec![ShellEffect::MenuChanged]
    }

    /// Start installing one confirmed release from `Available`.
    pub(super) fn install_update(&mut self, latest: Version) -> Vec<ShellEffect> {
        if self.update != (UpdateStatus::Available { latest: latest.clone() }) {
            return Vec::new();
        }
        let generation = self.next_update_generation();
        self.update = UpdateStatus::Installing { generation, latest: latest.clone() };
        vec![ShellEffect::MenuChanged, ShellEffect::UpdateRequest(UpdateRequest::Install { generation, latest })]
    }

    /// Settle one stamped install result.
    pub(super) fn update_installed(&mut self, generation: u64, ok: bool) -> Vec<ShellEffect> {
        let UpdateStatus::Installing { generation: current, latest } = self.update.clone() else {
            return Vec::new();
        };
        if current != generation {
            return Vec::new();
        }
        self.update = if ok { UpdateStatus::Current { version: latest } } else { UpdateStatus::Available { latest } };
        vec![ShellEffect::MenuChanged]
    }
}
