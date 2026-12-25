//! Appearance row adjustments shared by the Settings model.

use super::{SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, choice_adjustment};
use crate::config::SizeUnits;
use crate::config::writer::ConfigChange;

impl SettingsModel {
    /// Cycle the global byte-size display units.
    pub(super) fn adjust_size_units(
        &self,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        choice_adjustment(
            self,
            &[SizeUnits::Compact, SizeUnits::Binary, SizeUnits::Decimal, SizeUnits::Bytes],
            context.size_units(),
            direction,
            ConfigChange::SizeUnits,
        )
    }
}
