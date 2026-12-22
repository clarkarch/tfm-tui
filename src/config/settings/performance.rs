//! Optimization-category Settings rows: windowing, streaming, thumbnails, and the icon cache.
//!
//! The category label is `Optimization` while the settings live in the
//! `[performance]` TOML section.

use super::{
    SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRowId, next_index, on_off,
    size_adjustment, step_size,
};
use crate::config::schema::PerformanceKey;
use crate::config::writer::ConfigChange;

impl SettingsModel {
    pub(super) fn adjust_performance(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        match id {
            SettingsRowId::WindowedRendering => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::WindowedRendering(!context.windowed_rendering()),
            }),
            SettingsRowId::AnimationMaxItems => {
                let current = context.animation_max_items();
                let next = step_max_items(current, direction);
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::AnimationMaxItems(next),
                })
            }
            SettingsRowId::StreamedLoading => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::StreamedLoading(!context.streamed_loading()),
            }),
            SettingsRowId::Thumbnails => Some(SettingsAdjustment {
                settings: self.settings.clone(),
                change: ConfigChange::Thumbnails(!context.thumbnails()),
            }),
            SettingsRowId::ThumbnailFileCap => Some(size_adjustment(
                self,
                context.thumbnail_file_cap(),
                crate::config::performance::THUMBNAIL_FILE_CAP_RANGE,
                1,
                direction,
                ConfigChange::ThumbnailFileCap,
            )),
            SettingsRowId::ThumbnailCache => {
                let mode = next_cache_mode(context.thumbnail_cache(), direction)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::ThumbnailCache(mode) })
            }
            SettingsRowId::IconCache => {
                let mode = next_cache_mode(context.icon_cache(), direction)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconCache(mode) })
            }
            SettingsRowId::ArchiveIndexCache => {
                let mode = next_archive_cache_mode(context.archive_index_cache(), direction)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::ArchiveIndexCache(mode),
                })
            }
            _ => None,
        }
    }
}

/// The row identity for one performance key.
pub(super) fn row_id(key: PerformanceKey) -> SettingsRowId {
    match key {
        PerformanceKey::WindowedRendering => SettingsRowId::WindowedRendering,
        PerformanceKey::AnimationMaxItems => SettingsRowId::AnimationMaxItems,
        PerformanceKey::StreamedLoading => SettingsRowId::StreamedLoading,
        PerformanceKey::Thumbnails => SettingsRowId::Thumbnails,
        PerformanceKey::ThumbnailFileCap => SettingsRowId::ThumbnailFileCap,
        PerformanceKey::ThumbnailCache => SettingsRowId::ThumbnailCache,
        PerformanceKey::IconCache => SettingsRowId::IconCache,
        PerformanceKey::ArchiveIndexCache => SettingsRowId::ArchiveIndexCache,
    }
}

/// The current value text for one performance row.
pub(super) fn row_value(id: SettingsRowId, context: &SettingsContext) -> String {
    match id {
        SettingsRowId::WindowedRendering => on_off(context.windowed_rendering()),
        SettingsRowId::AnimationMaxItems => context.animation_max_items().to_string(),
        SettingsRowId::StreamedLoading => on_off(context.streamed_loading()),
        SettingsRowId::Thumbnails => on_off(context.thumbnails()),
        SettingsRowId::ThumbnailFileCap => format!("{} MiB", context.thumbnail_file_cap()),
        SettingsRowId::ThumbnailCache => context.thumbnail_cache().label().to_owned(),
        SettingsRowId::IconCache => context.icon_cache().label().to_owned(),
        SettingsRowId::ArchiveIndexCache => context.archive_index_cache().label().to_owned(),
        _ => String::new(),
    }
}

/// Step the global animation ceiling.
///
/// The row edits 0 to 2000, but a typed config may hold more. Step from the
/// real value instead of clamping it first: down reduces it, up wraps.
fn step_max_items(current: u32, direction: SettingDirection) -> u32 {
    const TOP: u32 = 2000;
    if current > TOP {
        match direction {
            SettingDirection::Previous => current.saturating_sub(100).max(TOP),
            SettingDirection::Next => 0,
        }
    } else {
        u32::from(step_size(u16::try_from(current).unwrap_or(0), (0, 2000), 100, direction))
    }
}

/// Cycle the archive index cache through off and memory: the disk tier is
/// deferred.
fn next_archive_cache_mode(
    current: crate::thumbs::CacheMode,
    direction: SettingDirection,
) -> Option<crate::thumbs::CacheMode> {
    let choices = [crate::thumbs::CacheMode::Off, crate::thumbs::CacheMode::Memory];
    let current_index = choices.iter().position(|choice| *choice == current)?;
    let next_index = next_index(current_index, choices.len(), direction)?;
    choices.get(next_index).copied()
}

/// Cycle one cache mode through off, memory, and disk.
fn next_cache_mode(current: crate::thumbs::CacheMode, direction: SettingDirection) -> Option<crate::thumbs::CacheMode> {
    let choices = [crate::thumbs::CacheMode::Off, crate::thumbs::CacheMode::Memory, crate::thumbs::CacheMode::Disk];
    let current_index = choices.iter().position(|choice| *choice == current)?;
    let next_index = next_index(current_index, choices.len(), direction)?;
    choices.get(next_index).copied()
}
