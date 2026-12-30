//! Cache lifecycle records, engine events, and transition outcomes.

use super::super::effect::IconEffectLook;
use super::super::raster::PixelBox;
use super::super::raster::{Coverage, RasterError, RgbaPixels};
use super::super::{IconRecipe, RasterTransparency};
use super::ColorChange;
use super::keys::{FinalRasterKey, RasterKey, RasterRequest};
use crate::cache::CacheMode;
use crate::theme::Color;
use std::sync::Arc;

/// The lifecycle record for one coverage request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheRecord {
    /// The request is waiting for a renderer.
    Queued {
        /// The exact request.
        request: RasterRequest,
    },
    /// The request is being rendered.
    Rendering {
        /// The exact request.
        request: RasterRequest,
        /// The generation that must match completion.
        generation: u64,
    },
    /// The request has final pixels.
    Ready {
        /// The final pixels, shared with the final-pixel cache.
        pixels: Arc<RgbaPixels>,
    },
    /// The request failed.
    Failed {
        /// The typed raster error.
        error: RasterError,
    },
}

impl CacheRecord {
    /// The request generation, when the record belongs to one.
    #[must_use]
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Queued { request } => Some(request.generation()),
            Self::Rendering { generation, .. } => Some(*generation),
            Self::Ready { .. } | Self::Failed { .. } => None,
        }
    }

    /// The unique request identity, when the record belongs to one.
    #[must_use]
    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Queued { request } | Self::Rendering { request, .. } => Some(request.request_id()),
            Self::Ready { .. } | Self::Failed { .. } => None,
        }
    }

    /// The ready pixels, when present.
    #[must_use]
    pub fn ready_pixels(&self) -> Option<&RgbaPixels> {
        match self {
            Self::Ready { pixels } => Some(pixels.as_ref()),
            _ => None,
        }
    }

    /// The failure, when present.
    #[must_use]
    pub fn failure(&self) -> Option<&RasterError> {
        match self {
            Self::Failed { error } => Some(error),
            _ => None,
        }
    }
}

/// One event accepted by the icon cache transition owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconEvent {
    /// Queue one render.
    Request {
        /// The coverage cache key.
        key: RasterKey,
        /// The complete recipe.
        recipe: IconRecipe,
        /// The physical pixel box.
        pixel_box: PixelBox,
        /// The requested tint.
        tint: Color,
        /// The resolved theme accent.
        accent: Color,
        /// The requested background.
        background: Color,
        /// The requested transparency mode.
        transparency: RasterTransparency,
        /// The canonical effect look.
        look: IconEffectLook,
        /// The request generation.
        generation: u64,
    },
    /// Store normalized coverage for one recipe and size.
    CoverageReady {
        /// The coverage cache key.
        key: RasterKey,
        /// The normalized alpha coverage.
        coverage: Coverage,
    },
    /// Mark one queued request as rendering.
    RenderStarted {
        /// The final-pixel cache key.
        key: FinalRasterKey,
        /// The request generation.
        generation: u64,
        /// The unique request identity.
        request_id: u64,
    },
    /// Complete one rendering request.
    RenderFinished {
        /// The final-pixel cache key.
        key: FinalRasterKey,
        /// The request generation.
        generation: u64,
        /// The unique request identity.
        request_id: u64,
        /// The final pixels.
        pixels: RgbaPixels,
    },
    /// Fail one rendering request.
    RenderFailed {
        /// The final-pixel cache key.
        key: FinalRasterKey,
        /// The request generation.
        generation: u64,
        /// The unique request identity.
        request_id: u64,
        /// The raster error.
        error: RasterError,
    },
    /// Advance the generation after a theme change.
    ThemeChanged {
        /// The new generation.
        generation: u64,
        /// Every theme color whose value changed.
        changed_colors: Vec<ColorChange>,
    },
    /// Advance the generation after a physical pixel-size change.
    PixelSizeChanged {
        /// The new generation.
        generation: u64,
    },
    /// Advance the generation after an icon-slot size change.
    IconSizeChanged {
        /// The new generation.
        generation: u64,
    },
    /// Invalidate final pixels and active requests.
    Invalidate {
        /// The new generation.
        generation: u64,
    },
    /// Change the cache mode.
    CacheModeChanged {
        /// The accepted cache mode.
        mode: CacheMode,
        /// The new generation.
        generation: u64,
    },
    /// Advance the generation for a presentation change that keeps pixels.
    ScrimChanged {
        /// The new generation.
        generation: u64,
    },
    /// Advance the generation for an icon effect change that keeps pixels.
    EffectChanged {
        /// The new generation.
        generation: u64,
    },
}

pub(super) struct RenderSpec {
    pub(super) recipe: IconRecipe,
    pub(super) pixel_box: PixelBox,
    pub(super) tint: Color,
    pub(super) accent: Color,
    pub(super) background: Color,
    pub(super) transparency: RasterTransparency,
    pub(super) look: IconEffectLook,
    pub(super) generation: u64,
}

/// Why one event did not change the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionReason {
    /// The event belonged to an older generation.
    StaleGeneration,
    /// The event did not match the record's current phase.
    InvalidTransition,
    /// The event was accepted.
    Accepted,
}

/// The observable result of one cache transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransitionResult {
    pub(super) changed: bool,
    pub(super) reason: TransitionReason,
}

impl TransitionResult {
    /// Whether the event changed the cache.
    #[must_use]
    pub fn changed(self) -> bool {
        self.changed
    }

    /// The transition reason.
    #[must_use]
    pub fn reason(self) -> TransitionReason {
        self.reason
    }
}
