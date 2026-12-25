//! Layout, behavior, preview, and search row adjustments.

use super::{
    SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRowId, choice_adjustment, next_index,
    size_adjustment,
};
use crate::browser::geometry::{
    ICON_SIZE_RANGE, LIST_ROW_HEIGHT_RANGE, LayoutChange, TILE_GAP_RANGE, TILE_HEIGHT_RANGE, TILE_WIDTH_RANGE,
    TruncatePosition, WrapMode,
};
use crate::config::writer::ConfigChange;
use crate::config::{DOUBLE_CLICK_MS_RANGE, PREVIEW_WIDTH_RANGE, SIDEBAR_WIDTH_RANGE, WHEEL_STEP_RANGE};

impl SettingsModel {
    /// Adjust one layout, behavior, or wrap row.
    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch for every derived row")]
    pub(super) fn adjust_layout(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        match id {
            SettingsRowId::TileWidth => {
                Some(size_adjustment(self, context.layout().tile_width(), TILE_WIDTH_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::TileWidth(value))
                }))
            }
            SettingsRowId::TileHeight => {
                Some(size_adjustment(self, context.layout().tile_height(), TILE_HEIGHT_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::TileHeight(value))
                }))
            }
            SettingsRowId::Gap => {
                Some(size_adjustment(self, context.layout().gap(), TILE_GAP_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::Gap(value))
                }))
            }
            SettingsRowId::IconSize => {
                Some(size_adjustment(self, context.layout().icon_size(), ICON_SIZE_RANGE, 1, direction, |value| {
                    ConfigChange::BrowserLayout(LayoutChange::IconSize(value))
                }))
            }
            SettingsRowId::ListRowHeight => Some(size_adjustment(
                self,
                context.layout().list_row_height(),
                LIST_ROW_HEIGHT_RANGE,
                1,
                direction,
                |value| ConfigChange::BrowserLayout(LayoutChange::ListRowHeight(value)),
            )),
            SettingsRowId::Wrap => {
                let choices = [WrapMode::None, WrapMode::Char, WrapMode::Word];
                let current_index = choices.iter().position(|choice| *choice == context.layout().wrap())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::BrowserLayout(LayoutChange::Wrap(mode)),
                })
            }
            SettingsRowId::SidebarWidth => Some(size_adjustment(
                self,
                context.sidebar_width(),
                SIDEBAR_WIDTH_RANGE,
                1,
                direction,
                ConfigChange::SidebarWidth,
            )),
            SettingsRowId::SidebarEnabled
            | SettingsRowId::SidebarTitle
            | SettingsRowId::SectionTitles
            | SettingsRowId::SidebarFolderIcons
            | SettingsRowId::TitlePosition
            | SettingsRowId::ShowRecent
            | SettingsRowId::ShowStarred
            | SettingsRowId::ShowTrash
            | SettingsRowId::ShowUserDirs
            | SettingsRowId::ShowBookmarks
            | SettingsRowId::ShowDevices
            | SettingsRowId::ShowFreeSpace => self.adjust_sidebar_toggle(id, direction, context),
            SettingsRowId::DoubleClickMs => Some(size_adjustment(
                self,
                context.double_click_ms(),
                DOUBLE_CLICK_MS_RANGE,
                50,
                direction,
                ConfigChange::DoubleClickMs,
            )),
            SettingsRowId::DragThresholdCells => Some(size_adjustment(
                self,
                context.drag_threshold_cells(),
                crate::config::DRAG_THRESHOLD_CELLS_RANGE,
                1,
                direction,
                ConfigChange::DragThresholdCells,
            )),
            SettingsRowId::LoadingDelayMs => Some(size_adjustment(
                self,
                context.loading_delay_ms(),
                crate::config::LOADING_DELAY_MS_RANGE,
                50,
                direction,
                ConfigChange::LoadingDelayMs,
            )),
            SettingsRowId::WheelStep => Some(size_adjustment(
                self,
                context.wheel_step(),
                WHEEL_STEP_RANGE,
                1,
                direction,
                ConfigChange::WheelStep,
            )),
            SettingsRowId::PreviewWidth => Some(size_adjustment(
                self,
                context.preview_width(),
                PREVIEW_WIDTH_RANGE,
                5,
                direction,
                ConfigChange::PreviewWidth,
            )),
            SettingsRowId::PreviewEnabled => {
                let enabled = !context.preview_enabled();
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::PreviewEnabled(enabled),
                })
            }
            SettingsRowId::PreviewWrap => {
                let choices = [WrapMode::None, WrapMode::Char, WrapMode::Word];
                let current_index = choices.iter().position(|choice| *choice == context.preview_wrap())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let mode = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::PreviewWrap(mode) })
            }
            SettingsRowId::PreviewLineNumbers => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewLineNumbers(!context.preview_line_numbers()),
            }),
            SettingsRowId::PreviewMarkdownStyle => choice_adjustment(
                self,
                &[crate::config::preview::MarkdownStyle::Rendered, crate::config::preview::MarkdownStyle::Source],
                context.preview_markdown_style(),
                direction,
                ConfigChange::PreviewMarkdownStyle,
            ),
            SettingsRowId::PreviewInfo => choice_adjustment(
                self,
                &[
                    crate::config::preview::InfoMode::Name,
                    crate::config::preview::InfoMode::Path,
                    crate::config::preview::InfoMode::Both,
                    crate::config::preview::InfoMode::None,
                ],
                context.preview_info(),
                direction,
                ConfigChange::PreviewInfo,
            ),
            SettingsRowId::PreviewInfoDetails => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewInfoDetails(!context.preview_info_details()),
            }),
            SettingsRowId::PreviewDivider => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewDivider(!context.preview_divider()),
            }),
            SettingsRowId::PreviewEntryStyle => choice_adjustment(
                self,
                &[crate::config::preview::EntryStyle::Tree, crate::config::preview::EntryStyle::List],
                context.preview_entry_style(),
                direction,
                ConfigChange::PreviewEntryStyle,
            ),
            SettingsRowId::PreviewFolderSummary => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewFolderSummary(!context.preview_folder_summary()),
            }),
            SettingsRowId::PreviewTreeStyle => choice_adjustment(
                self,
                &[
                    crate::config::preview::TreeStyle::Line,
                    crate::config::preview::TreeStyle::Rounded,
                    crate::config::preview::TreeStyle::Hybrid,
                    crate::config::preview::TreeStyle::Ascii,
                ],
                context.preview_tree_style(),
                direction,
                ConfigChange::PreviewTreeStyle,
            ),
            SettingsRowId::PreviewFolderIcons => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewFolderIcons(!context.preview_folder_icons()),
            }),
            SettingsRowId::PreviewTreeConnectorColor => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::PreviewTreeConnectorColor(!context.preview_tree_connector_color()),
            }),
            SettingsRowId::TypeToSearch => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::TypeToSearch(!context.type_to_search()),
            }),
            SettingsRowId::SearchArrowNavigation => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::SearchArrowNavigation(!context.search_arrow_navigation()),
            }),
            SettingsRowId::RecursiveSearch => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::RecursiveSearch(!context.recursive_search()),
            }),
            SettingsRowId::MatchHighlight => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::MatchHighlight(!context.match_highlight()),
            }),
            SettingsRowId::HiddenMuted => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::HiddenMuted(!context.hidden_muted()),
            }),
            SettingsRowId::FolderIcons => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::FolderIcons(!context.folder_icons()),
            }),
            SettingsRowId::TabBar => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::TabBar(!context.tab_bar()),
            }),
            SettingsRowId::DualPane => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::DualPane(!context.dual_pane()),
            }),
            SettingsRowId::ResizeEdges => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::ResizeEdges(!context.resize_edges()),
            }),
            SettingsRowId::TruncatePosition => {
                let choices = [TruncatePosition::Left, TruncatePosition::Middle, TruncatePosition::Right];
                let current_index = choices.iter().position(|choice| *choice == context.layout().truncate())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let position = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::BrowserLayout(LayoutChange::Truncate(position)),
                })
            }
            _ => None,
        }
    }
}
