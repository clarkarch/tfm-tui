//! Performance (Optimization) settings: rendering and cache tradeoffs.
//!
//! These rows share the `[performance]` TOML section even though the user
//! visible category label is `Optimization`.

use super::{
    ConfigKey, SettingGate, SettingKind, SettingSpec, SettingValue, SettingsCategory, SettingsPresentation,
    ValidationError, validate_size,
};
use toml::Value;

/// One performance setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerformanceKey {
    /// Whether only the visible rows plus overscan are mounted.
    WindowedRendering,
    /// Whether directory pages and search hits paint as they arrive.
    StreamedLoading,
    /// Whether thumbnails are generated.
    Thumbnails,
    /// The largest eligible source file in MiB.
    ThumbnailFileCap,
    /// How much of a generated thumbnail is cached.
    ThumbnailCache,
    /// How much rasterized icon coverage is cached.
    IconCache,
    /// How the archive member index is cached.
    ArchiveIndexCache,
    /// The item ceiling shared by every animation adapter.
    AnimationMaxItems,
}

pub(super) const WINDOWED_RENDERING_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::WindowedRendering),
    section: "performance",
    toml_key: "windowed-rendering",
    kind: SettingKind::Boolean,
    label: "Windowed rendering",
    category: SettingsCategory::Performance,
    default_text: "true",
    help: "Draw only the visible rows plus a few more.",
    tradeoff: Some("Off draws every file, which uses more memory in huge folders."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const ANIMATION_MAX_ITEMS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::AnimationMaxItems),
    section: "performance",
    toml_key: "animation-max-items",
    kind: SettingKind::Integer,
    label: "Animation max items",
    category: SettingsCategory::Performance,
    default_text: "500",
    help: "Above this many items a surface skips its animation; 0 never animates.",
    tradeoff: Some("Lower keeps huge folders instant but drops the animation earlier."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const STREAMED_LOADING_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::StreamedLoading),
    section: "performance",
    toml_key: "streamed-loading",
    kind: SettingKind::Boolean,
    label: "Streamed loading",
    category: SettingsCategory::Performance,
    default_text: "true",
    help: "Show files and search results page by page as they arrive.",
    tradeoff: Some("Off waits for the whole folder before the first item."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const THUMBNAILS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::Thumbnails),
    section: "performance",
    toml_key: "thumbnails",
    kind: SettingKind::Boolean,
    label: "Thumbnails",
    category: SettingsCategory::Performance,
    default_text: "true",
    help: "Show image and video thumbnails instead of icons.",
    tradeoff: Some("Off cancels pending work and shows icons instead."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const THUMBNAIL_FILE_CAP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::ThumbnailFileCap),
    section: "performance",
    toml_key: "thumbnail-file-cap",
    kind: SettingKind::Integer,
    label: "Thumbnail file cap",
    category: SettingsCategory::Performance,
    default_text: "25",
    help: "Largest file in MiB that still gets a thumbnail, from 1 to 256.",
    tradeoff: Some("Files above it keep their icon."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Performance(PerformanceKey::Thumbnails), allowed: &["true"] }),
};

pub(super) const THUMBNAIL_CACHE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::ThumbnailCache),
    section: "performance",
    toml_key: "thumbnail-cache",
    kind: SettingKind::CacheMode,
    label: "Thumbnail cache",
    category: SettingsCategory::Performance,
    default_text: "disk",
    help: "Keep ready thumbnails off, in memory, or on disk across restarts.",
    tradeoff: Some("Disk keeps restarts fast but uses up to 256 MiB; off rebuilds every visit."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Performance(PerformanceKey::Thumbnails), allowed: &["true"] }),
};

pub(super) const ICON_CACHE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::IconCache),
    section: "performance",
    toml_key: "icon-cache",
    kind: SettingKind::CacheMode,
    label: "Icon cache",
    category: SettingsCategory::Performance,
    default_text: "disk",
    help: "Keep drawn icons off, in memory, or on disk across restarts.",
    tradeoff: Some("Disk keeps restarts fast but uses up to 8 MiB; off redraws every icon."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::IconMode, allowed: &["raster", "blocks"] }),
};

pub(super) const ARCHIVE_INDEX_CACHE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Performance(PerformanceKey::ArchiveIndexCache),
    section: "performance",
    toml_key: "archive-index-cache",
    kind: SettingKind::CacheMode,
    label: "Archive index cache",
    category: SettingsCategory::Performance,
    default_text: "memory",
    help: "Keep a browsed archive's file list off or in memory.",
    tradeoff: Some("Off rebuilds it on every visit; memory keeps it handy."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) fn validate_performance(key: PerformanceKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        PerformanceKey::WindowedRendering => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::performance_windowed_rendering()),
        },
        PerformanceKey::StreamedLoading => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::performance_streamed_loading()),
        },
        PerformanceKey::Thumbnails => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::performance_thumbnails()),
        },
        PerformanceKey::ThumbnailFileCap => validate_size(
            value,
            crate::config::THUMBNAIL_FILE_CAP_RANGE,
            ValidationError::performance_thumbnail_file_cap,
        ),
        PerformanceKey::ThumbnailCache => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::performance_thumbnail_cache());
            };
            crate::thumbs::CacheMode::parse(text)
                .map(SettingValue::CacheMode)
                .map_err(|_| ValidationError::performance_thumbnail_cache())
        }
        PerformanceKey::IconCache => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::performance_icon_cache());
            };
            crate::thumbs::CacheMode::parse(text)
                .map(SettingValue::CacheMode)
                .map_err(|_| ValidationError::performance_icon_cache())
        }
        PerformanceKey::ArchiveIndexCache => {
            // A disk tier is deferred, so only off and memory are accepted.
            match value.as_str().and_then(|text| crate::thumbs::CacheMode::parse(text).ok()) {
                Some(mode @ (crate::thumbs::CacheMode::Off | crate::thumbs::CacheMode::Memory)) => {
                    Ok(SettingValue::CacheMode(mode))
                }
                _ => Err(ValidationError::performance_archive_index_cache()),
            }
        }
        PerformanceKey::AnimationMaxItems => match value.as_integer().and_then(|number| u32::try_from(number).ok()) {
            Some(count) => Ok(SettingValue::Integer(i64::from(count))),
            None => Err(ValidationError::performance_animation_max_items()),
        },
    }
}

impl ValidationError {
    pub(super) fn performance_windowed_rendering() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn performance_streamed_loading() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn performance_thumbnails() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn performance_thumbnail_file_cap() -> Self {
        Self { expected: "an integer from 1 to 256", fallback: "25" }
    }

    pub(super) fn performance_thumbnail_cache() -> Self {
        Self { expected: "one of off, memory, disk", fallback: "'disk'" }
    }

    pub(super) fn performance_icon_cache() -> Self {
        Self { expected: "one of off, memory, disk", fallback: "'disk'" }
    }

    pub(super) fn performance_archive_index_cache() -> Self {
        Self { expected: "one of off, memory", fallback: "'memory'" }
    }

    pub(super) fn performance_animation_max_items() -> Self {
        Self { expected: "an integer from 0 to 4294967295", fallback: "500" }
    }
}
