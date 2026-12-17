//! Status bar row adjustments.

use super::{
    SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRowId, choice_adjustment,
    size_adjustment,
};
use crate::config::status_bar::{Alignment, BarPosition, CountStyle, SizeFormat, StatusClick, StatusSurface};
use crate::config::writer::ConfigChange;

impl SettingsModel {
    /// Adjust one status bar row.
    pub(super) fn adjust_status(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let status = context.status_bar();
        let next = |current: bool, change: fn(bool) -> ConfigChange| {
            Some(SettingsAdjustment { settings: self.settings.clone(), change: change(!current) })
        };
        match id {
            SettingsRowId::StatusEnabled => next(status.enabled(), ConfigChange::StatusBarEnabled),
            SettingsRowId::StatusShowSize => next(status.show_size(), ConfigChange::StatusBarShowSize),
            SettingsRowId::StatusShowHidden => next(status.show_hidden(), ConfigChange::StatusBarShowHidden),
            SettingsRowId::StatusShowBreakdown => next(status.show_breakdown(), ConfigChange::StatusBarShowBreakdown),
            SettingsRowId::StatusShowSort => next(status.show_sort(), ConfigChange::StatusBarShowSort),
            SettingsRowId::StatusShowView => next(status.show_view(), ConfigChange::StatusBarShowView),
            SettingsRowId::StatusTransient => next(status.transient(), ConfigChange::StatusBarTransient),
            SettingsRowId::StatusTransientNavigation => {
                next(status.transient_navigation(), ConfigChange::StatusBarTransientNavigation)
            }
            SettingsRowId::StatusAlign => choice_adjustment(
                self,
                &[Alignment::Left, Alignment::Center, Alignment::Right],
                status.align(),
                direction,
                ConfigChange::StatusBarAlign,
            ),
            SettingsRowId::StatusSurface => choice_adjustment(
                self,
                &[StatusSurface::File, StatusSurface::Raised, StatusSurface::Transparent],
                status.surface(),
                direction,
                ConfigChange::StatusBarSurface,
            ),
            SettingsRowId::StatusCount => choice_adjustment(
                self,
                &[CountStyle::None, CountStyle::Selected, CountStyle::SelectedOfTotal],
                status.count(),
                direction,
                ConfigChange::StatusBarCount,
            ),
            SettingsRowId::StatusSizeFormat => choice_adjustment(
                self,
                &[SizeFormat::Human, SizeFormat::Bytes],
                status.size_format(),
                direction,
                ConfigChange::StatusBarSizeFormat,
            ),
            SettingsRowId::StatusClick => choice_adjustment(
                self,
                &[StatusClick::None, StatusClick::InvertSelection, StatusClick::ClearSelection],
                status.click(),
                direction,
                ConfigChange::StatusBarClick,
            ),
            SettingsRowId::StatusPosition => choice_adjustment(
                self,
                &[BarPosition::Bottom, BarPosition::Top],
                status.position(),
                direction,
                ConfigChange::StatusBarPosition,
            ),
            SettingsRowId::StatusPadding => Some(size_adjustment(
                self,
                status.padding(),
                crate::config::status_bar::STATUS_PADDING_RANGE,
                1,
                direction,
                ConfigChange::StatusBarPadding,
            )),
            SettingsRowId::StatusTransientMs => Some(size_adjustment(
                self,
                status.transient_ms(),
                crate::config::status_bar::TRANSIENT_MS_RANGE,
                250,
                direction,
                ConfigChange::StatusBarTransientMs,
            )),
            _ => None,
        }
    }
}
