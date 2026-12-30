//! Appearance row adjustments shared by the Settings model.

use super::{
    SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRowId, choice_adjustment,
    labels::{next_index, step_size},
};
use crate::config::writer::ConfigChange;
use crate::config::{
    ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_BLOCK_RANGE, ICON_EFFECT_INTENSITY_DEFAULT, ICON_EFFECT_INTENSITY_RANGE,
    ICON_EFFECT_SPREAD_DEFAULT, ICON_EFFECT_SPREAD_RANGE, IconEffect, IconEffectChange, IconEffectDirection, SizeUnits,
};
use crate::icons::{IconMode, IconStyle};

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

    /// Cycle or step one icon presentation row.
    pub(super) fn adjust_icons(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        match id {
            SettingsRowId::IconStyle => {
                let choices = [IconStyle::Filled, IconStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.icons.style())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconStyle(style) })
            }
            SettingsRowId::IconMode => {
                let choices = [IconMode::Raster, IconMode::Blocks, IconMode::Glyph];
                let current_index = choices.iter().position(|choice| *choice == context.icons.mode())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconMode(mode) })
            }
            SettingsRowId::IconEffect
            | SettingsRowId::IconEffectIntensity
            | SettingsRowId::IconEffectDirection
            | SettingsRowId::IconEffectSpread
            | SettingsRowId::IconEffectBlock => Some(self.adjust_icon_effect(id, direction, context)),
            _ => None,
        }
    }

    /// Cycle or step one icon effect row.
    pub(super) fn adjust_icon_effect(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> SettingsAdjustment {
        let effect = context.icons().effect();
        let change = match id {
            SettingsRowId::IconEffect => {
                let current = IconEffect::ALL.iter().position(|candidate| *candidate == effect.effect()).unwrap_or(0);
                let index = next_index(current, IconEffect::ALL.len(), direction).unwrap_or(0);
                IconEffectChange::Effect(IconEffect::ALL.get(index).copied().unwrap_or_default())
            }
            SettingsRowId::IconEffectIntensity => {
                let stepped = step_size(u16::from(effect.intensity()), ICON_EFFECT_INTENSITY_RANGE, 10, direction);
                IconEffectChange::Intensity(u8::try_from(stepped).unwrap_or(ICON_EFFECT_INTENSITY_DEFAULT))
            }
            SettingsRowId::IconEffectDirection => {
                let current =
                    IconEffectDirection::ALL.iter().position(|candidate| *candidate == effect.direction()).unwrap_or(0);
                let index = next_index(current, IconEffectDirection::ALL.len(), direction).unwrap_or(0);
                IconEffectChange::Direction(IconEffectDirection::ALL.get(index).copied().unwrap_or_default())
            }
            SettingsRowId::IconEffectSpread => {
                let stepped = step_size(u16::from(effect.spread()), ICON_EFFECT_SPREAD_RANGE, 5, direction);
                IconEffectChange::Spread(u8::try_from(stepped).unwrap_or(ICON_EFFECT_SPREAD_DEFAULT))
            }
            _ => {
                let stepped = step_size(u16::from(effect.block()), ICON_EFFECT_BLOCK_RANGE, 1, direction);
                IconEffectChange::Block(u8::try_from(stepped).unwrap_or(ICON_EFFECT_BLOCK_DEFAULT))
            }
        };
        SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconEffect(change) }
    }
}
