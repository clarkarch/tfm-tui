//! The bounded icon caches and their single transition owner.
//!
//! ## States
//!
//! - The cache mode is `Off`, `Memory`, or `Disk`.
//! - Each request record is `Queued`, `Rendering`, `Ready`, or `Failed`.
//!
//! ## Events
//!
//! - `CacheModeChanged { mode, generation }`.
//! - `EffectChanged { generation }` advances while keeping settled pixels
//!   and coverage.
//! - A request, coverage completion, render start/finish/failure, and the
//!   generation-advancing invalidation events.
//!
//! ## Invariants
//!
//! - Entering `Off` advances the generation and clears every pixel layer.
//! - Leaving `Off` keeps every layer, including mounted ready pixels.
//! - The layers share one byte budget, trimmed by oldest eviction.
//! - `request` never serves from `final_pixels` in `Off`.
//! - In `Off`, a coverage or finished render skips its pixel store but still
//!   records the handoff, so the request can still settle.
//! - A stale mode change is discarded.

mod bounded;
mod cache;
mod diagnostics;
mod engine;
mod errors;
mod keys;
mod records;

pub use bounded::BoundedCache;
pub use cache::IconCache;
pub use diagnostics::IconDiagnostics;
pub use engine::{FallbackRaster, IconEngine};
pub use errors::{IconRenderError, LookupOutcome};
pub use keys::{FinalRasterKey, RasterKey, RasterRequest};
pub use records::{CacheRecord, IconEvent, TransitionReason, TransitionResult};

use crate::theme::Color;

/// The rasterizer version folded into every cache key.
pub const RENDERER_VERSION: u32 = 3;

/// The default number of entries kept in each icon cache layer.
pub const DEFAULT_CACHE_CAPACITY: usize = 512;

/// The default shared byte bound across icon cache layers.
pub const DEFAULT_CACHE_BYTES: u64 = 32 * 1024 * 1024;

/// One theme color that changed between two published themes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorChange {
    old: Color,
    new: Color,
}

impl ColorChange {
    /// Create one changed theme color.
    #[must_use]
    pub const fn new(old: Color, new: Color) -> Self {
        Self { old, new }
    }
}

#[cfg(test)]
mod tests {
    use super::{FallbackRaster, FinalRasterKey, IconCache, IconEvent, RasterKey, TransitionReason};
    use crate::icons::catalog::Catalog;
    use crate::icons::effect::{ArtFrame, IconEffect, IconEffectLook, IconEffectSettings};
    use crate::icons::raster::{Coverage, PixelBox, RgbaPixels};
    use crate::icons::{IconRecipe, IconStyle, RasterTransparency};
    use crate::theme::Color;

    fn recipe() -> IconRecipe {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist");
        IconRecipe::Glyph {
            role: role.clone(),
            codepoint: catalog.glyph(role).expect("the Rust glyph should exist").filled(),
            style: IconStyle::Filled,
        }
    }

    fn key(recipe: &IconRecipe, pixel_box: PixelBox) -> RasterKey {
        RasterKey::new(recipe, pixel_box, ArtFrame::Full, "font-v1", 1)
    }

    /// The final key every test uses for its request tint pair.
    fn record_key(key: &RasterKey) -> FinalRasterKey {
        FinalRasterKey::new(
            key.clone(),
            Color::from_rgb(1, 2, 3),
            Color::from_rgb(60, 130, 230),
            Color::from_rgb(4, 5, 6),
            RasterTransparency::Flatten,
            IconEffectLook::Off,
            1,
        )
    }

    fn pixels(width: u32, height: u32) -> RgbaPixels {
        RgbaPixels::test_fixture(width, height)
    }

    fn request_id(cache: &IconCache, key: &RasterKey) -> u64 {
        cache
            .record(&record_key(key))
            .and_then(super::CacheRecord::request_id)
            .expect("the queued request should have an identity")
    }

    fn request_id_for(cache: &IconCache, key: &FinalRasterKey) -> u64 {
        cache.record(key).and_then(super::CacheRecord::request_id).expect("the queued request should have an identity")
    }

    #[test]
    fn effect_look_changes_the_final_key_but_ignored_parameters_do_not() {
        let recipe = recipe();
        let box_ = PixelBox::new(32, 32).expect("the size should be valid");
        let tint = Color::from_rgb(1, 2, 3);
        let background = Color::from_rgb(4, 5, 6);
        let shadow = IconEffectSettings::default().with_effect(IconEffect::Shadow);
        let look = shadow.look();
        assert_eq!(look.frame(), ArtFrame::EffectInset);
        let shadow_key = FinalRasterKey::new(
            RasterKey::new(&recipe, box_, look.frame(), "font-v1", 1),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            look,
            1,
        );
        let edited_block = shadow.with_block(9);
        assert_eq!(edited_block.look(), look, "shadow ignores block");
        let same_key = FinalRasterKey::new(
            RasterKey::new(&recipe, box_, look.frame(), "font-v1", 1),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            edited_block.look(),
            1,
        );
        assert_eq!(shadow_key, same_key);

        let glow = IconEffectSettings::default().with_effect(IconEffect::Glow);
        let glow_key = FinalRasterKey::new(
            RasterKey::new(&recipe, box_, glow.look().frame(), "font-v1", 1),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            glow.look(),
            1,
        );
        assert_ne!(shadow_key, glow_key, "a different canonical look changes the final key");

        let pixelate = IconEffectSettings::default()
            .with_effect(IconEffect::Pixelate)
            .with_direction(crate::icons::effect::IconEffectDirection::Left)
            .with_spread(100);
        let pixelate_edited = pixelate.with_direction(crate::icons::effect::IconEffectDirection::Up).with_spread(0);
        assert_eq!(pixelate.look(), pixelate_edited.look(), "pixelate ignores direction and spread");

        let zero = shadow.with_intensity(0);
        assert_eq!(zero.look(), IconEffectLook::Off);
        let off_key = FinalRasterKey::new(
            RasterKey::new(&recipe, box_, ArtFrame::Full, "font-v1", 1),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            IconEffectLook::Off,
            1,
        );
        let zero_key = FinalRasterKey::new(
            RasterKey::new(&recipe, box_, zero.frame(), "font-v1", 1),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            zero.look(),
            1,
        );
        assert_eq!(off_key, zero_key, "intensity zero canonicalizes to off");
    }

    #[test]
    fn effect_change_keeps_coverage_and_settled_pixels_and_reuses_the_other_variant() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let shadow = IconEffectSettings::default().with_effect(IconEffect::Shadow).look();
        let glow = IconEffectSettings::default().with_effect(IconEffect::Glow).look();
        let coverage_key = |look: IconEffectLook| RasterKey::new(&recipe, pixel_box, look.frame(), "font-v1", 1);
        let final_key = |look: IconEffectLook| {
            FinalRasterKey::new(
                coverage_key(look),
                Color::from_rgb(1, 2, 3),
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(4, 5, 6),
                RasterTransparency::Flatten,
                look,
                1,
            )
        };
        let request = |look: IconEffectLook, generation| IconEvent::Request {
            key: coverage_key(look),
            recipe: recipe.clone(),
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look,
            generation,
        };
        cache.transition(request(shadow, 0));
        let id = request_id_for(&cache, &final_key(shadow));
        cache.transition(IconEvent::CoverageReady {
            key: coverage_key(shadow),
            coverage: Coverage::test_fixture(32, 32),
        });
        cache.transition(IconEvent::RenderStarted { key: final_key(shadow), generation: 0, request_id: id });
        cache.transition(IconEvent::RenderFinished {
            key: final_key(shadow),
            generation: 0,
            request_id: id,
            pixels: pixels(32, 32),
        });
        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 1);

        let changed = cache.transition(IconEvent::EffectChanged { generation: 1 });
        assert!(changed.changed());
        assert_eq!(cache.generation(), 1);
        assert_eq!(cache.coverage_count(), 1, "coverage stays");
        assert_eq!(cache.final_pixel_count(), 1, "the shadow variant stays settled");
        assert!(matches!(cache.record(&final_key(shadow)), Some(super::CacheRecord::Ready { .. })));

        cache.transition(request(glow, 1));
        let glow_id = request_id_for(&cache, &final_key(glow));
        cache.transition(IconEvent::RenderStarted { key: final_key(glow), generation: 1, request_id: glow_id });
        cache.transition(IconEvent::RenderFinished {
            key: final_key(glow),
            generation: 1,
            request_id: glow_id,
            pixels: pixels(32, 32),
        });
        assert_eq!(cache.coverage_count(), 1, "the frame is shared across active effects");
        assert_eq!(cache.final_pixel_count(), 2);

        cache.transition(IconEvent::EffectChanged { generation: 2 });
        assert!(cache.final_pixels(&final_key(shadow)).is_some());
        cache.transition(request(shadow, 2));
        assert_eq!(cache.diagnostics().cache_hits(), 1, "switching back reuses the shadow variant");
    }

    #[test]
    fn a_fallback_raster_carries_the_active_effect_look() {
        let mut engine = super::IconEngine::new(4).expect("the bundled font loads");
        let recipe =
            IconRecipe::ProceduralFile { extension: String::new(), category: crate::icons::FileCategory::Generic };
        let look = IconEffectSettings::default().with_effect(IconEffect::Shadow).look();
        let pixel_box = PixelBox::new(32, 32).expect("the size is valid");
        let tint = Color::from_rgb(200, 120, 60);
        let background = Color::from_rgb(10, 20, 30);
        let coverage = Coverage::test_fixture(32, 32);
        let pixels = RgbaPixels::test_fixture(32, 32);
        let finished = engine.finish_fallback(FallbackRaster {
            recipe: recipe.clone(),
            pixel_box,
            tint,
            accent: Color::from_rgb(60, 130, 230),
            background,
            transparency: RasterTransparency::Flatten,
            look,
            coverage,
            pixels,
        });
        assert!(finished);
        let key = FinalRasterKey::new(
            RasterKey::new(
                &recipe,
                pixel_box,
                look.frame(),
                crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
                super::RENDERER_VERSION,
            ),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            look,
            super::RENDERER_VERSION,
        );
        assert!(matches!(engine.cache().record(&key), Some(super::CacheRecord::Ready { .. })));

        let off_key = FinalRasterKey::new(
            RasterKey::new(
                &recipe,
                pixel_box,
                ArtFrame::Full,
                crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
                super::RENDERER_VERSION,
            ),
            tint,
            Color::from_rgb(60, 130, 230),
            background,
            RasterTransparency::Flatten,
            IconEffectLook::Off,
            super::RENDERER_VERSION,
        );
        assert!(engine.cache().record(&off_key).is_none(), "the fallback did not use the off look");
    }

    #[test]
    fn the_final_key_ignores_background_in_alpha_mode() {
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let coverage = key(&recipe, pixel_box);
        let first = FinalRasterKey::new(
            coverage.clone(),
            Color::from_rgb(1, 2, 3),
            Color::from_rgb(60, 130, 230),
            Color::from_rgb(4, 5, 6),
            RasterTransparency::Alpha,
            IconEffectLook::Off,
            1,
        );
        let second = FinalRasterKey::new(
            coverage,
            Color::from_rgb(1, 2, 3),
            Color::from_rgb(60, 130, 230),
            Color::from_rgb(40, 50, 60),
            RasterTransparency::Alpha,
            IconEffectLook::Off,
            1,
        );

        assert_eq!(first, second);
    }

    #[test]
    fn a_stale_completion_is_discarded() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe: recipe.clone(),
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::IconSizeChanged { generation: 1 });

        let result = cache.transition(IconEvent::RenderFinished {
            key: record_key,
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });

        assert!(!result.changed());
        assert_eq!(result.reason(), TransitionReason::StaleGeneration);
        assert_eq!(cache.record_count(), 0);
    }

    #[test]
    fn a_mismatched_request_does_not_advance_the_generation() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        cache.transition(IconEvent::Request {
            key: key(&recipe, pixel_box),
            recipe: recipe.clone(),
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        assert_eq!(cache.record_count(), 1);

        // The key's box disagrees with the spec's, so the event is invalid even
        // though it carries a newer generation.
        let other_box = PixelBox::new(16, 16).expect("the size should be valid");
        let result = cache.transition(IconEvent::Request {
            key: key(&recipe, pixel_box),
            recipe,
            pixel_box: other_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 1,
        });

        assert_eq!(result.reason(), TransitionReason::InvalidTransition);
        assert_eq!(cache.generation(), 0, "a rejected request leaves the generation alone");
        assert_eq!(cache.record_count(), 1, "the active record survives");
    }

    #[test]
    fn entering_off_clears_every_layer_and_blocks_final_hits() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe: recipe.clone(),
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(32, 32) });
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });
        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 1);

        let changed =
            cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 1 });

        assert!(changed.changed());
        assert_eq!(cache.mode(), crate::cache::CacheMode::Off);
        assert_eq!(cache.record_count(), 0);
        assert_eq!(cache.coverage_count(), 0);
        assert_eq!(cache.final_pixel_count(), 0);
        assert!(cache.final_pixels(&record_key).is_none());

        let outcome = cache.transition(IconEvent::Request {
            key,
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 1,
        });
        assert!(outcome.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Queued { .. })), "off never hits");
    }

    #[test]
    fn off_skips_pixel_stores_but_still_records_the_handoff() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 1 });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 1,
        });
        let request_id = request_id(&cache, &key);

        let stored =
            cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(32, 32) });
        assert!(stored.changed());
        assert_eq!(cache.coverage_count(), 0);

        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 1, request_id });
        let finished = cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 1,
            request_id,
            pixels: pixels(32, 32),
        });
        assert!(finished.changed(), "the handoff still settles");
        assert_eq!(cache.final_pixel_count(), 0);
        assert!(cache.record(&record_key).and_then(super::CacheRecord::ready_pixels).is_some());
    }

    #[test]
    fn leaving_off_keeps_every_layer_and_mounted_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 1 });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 1,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 1, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 1,
            request_id,
            pixels: pixels(32, 32),
        });

        let changed =
            cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Disk, generation: 2 });

        assert!(changed.changed());
        assert!(cache.record(&record_key).and_then(super::CacheRecord::ready_pixels).is_some());
        assert_eq!(cache.mode(), crate::cache::CacheMode::Disk);

        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Memory, generation: 3 });
        assert!(cache.record(&record_key).is_some(), "memory keeps the mounted record");
    }

    #[test]
    fn a_stale_mode_change_is_discarded() {
        let mut cache = IconCache::new(4);
        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 3 });
        let stale =
            cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Disk, generation: 2 });
        assert!(!stale.changed());
        assert_eq!(stale.reason(), TransitionReason::StaleGeneration);
        assert_eq!(cache.mode(), crate::cache::CacheMode::Off);
    }

    #[test]
    fn a_failed_render_leaves_no_ready_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFailed {
            key: record_key.clone(),
            generation: 0,
            request_id,
            error: crate::icons::raster::RasterError::Paint("test"),
        });

        let record = cache.record(&record_key).expect("the failed record should exist");
        assert!(record.ready_pixels().is_none());
        assert!(record.failure().is_some());
        assert_eq!(cache.final_pixel_count(), 0);
    }

    #[test]
    fn a_theme_change_keeps_coverage_and_removes_only_changed_final_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);

        cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(32, 32) });
        for tint in [Color::from_rgb(1, 2, 3), Color::from_rgb(20, 30, 40)] {
            let record = FinalRasterKey::new(
                key.clone(),
                tint,
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(4, 5, 6),
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            );
            cache.transition(IconEvent::Request {
                key: key.clone(),
                recipe: recipe.clone(),
                pixel_box,
                tint,
                accent: Color::from_rgb(60, 130, 230),
                background: Color::from_rgb(4, 5, 6),
                transparency: RasterTransparency::Flatten,
                look: IconEffectLook::Off,
                generation: 0,
            });
            let request_id = request_id_for(&cache, &record);
            cache.transition(IconEvent::RenderStarted { key: record.clone(), generation: 0, request_id });
            cache.transition(IconEvent::RenderFinished {
                key: record,
                generation: 0,
                request_id,
                pixels: pixels(32, 32),
            });
        }

        cache.transition(IconEvent::ThemeChanged {
            generation: 1,
            changed_colors: vec![super::ColorChange::new(Color::from_rgb(1, 2, 3), Color::from_rgb(10, 20, 30))],
        });

        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 1);
    }

    #[test]
    fn a_theme_change_removes_final_pixels_keyed_by_the_old_accent() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let old_accent = Color::from_rgb(60, 130, 230);
        let new_accent = Color::from_rgb(220, 120, 40);
        let record = FinalRasterKey::new(
            key.clone(),
            Color::from_rgb(1, 2, 3),
            old_accent,
            Color::from_rgb(4, 5, 6),
            RasterTransparency::Flatten,
            IconEffectLook::Off,
            1,
        );
        cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(32, 32) });
        cache.transition(IconEvent::Request {
            key,
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: old_accent,
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id_for(&cache, &record);
        cache.transition(IconEvent::RenderStarted { key: record.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record.clone(),
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });
        assert_eq!(cache.final_pixel_count(), 1);
        cache.transition(IconEvent::ThemeChanged {
            generation: 1,
            changed_colors: vec![super::ColorChange::new(old_accent, new_accent)],
        });
        assert_eq!(cache.final_pixel_count(), 0, "the accent-keyed final pixels are invalidated");
        assert_eq!(cache.coverage_count(), 1, "coverage stays reusable");
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one test enumerates every output-affecting key input")]
    fn the_final_key_tracks_every_output_affecting_input() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let rust_role = catalog.role("language-rust").expect("the Rust role should exist").clone();
        let python_role = catalog.role("language-python").expect("the Python role should exist").clone();
        let rust = IconRecipe::Glyph {
            role: rust_role.clone(),
            codepoint: catalog.glyph(&rust_role).expect("the Rust glyph should exist").filled(),
            style: IconStyle::Filled,
        };
        let python = IconRecipe::Glyph {
            role: python_role.clone(),
            codepoint: catalog.glyph(&python_role).expect("the Python glyph should exist").filled(),
            style: IconStyle::Filled,
        };
        let rust_codepoint = catalog.glyph(&rust_role).expect("the Rust glyph should exist").filled();
        let outline = IconRecipe::Glyph { role: rust_role, codepoint: rust_codepoint, style: IconStyle::Outline };
        let size = PixelBox::new(32, 32).expect("the size should be valid");
        let other_size = PixelBox::new(33, 32).expect("the size should be valid");
        let tint = Color::from_rgb(1, 2, 3);
        let background = Color::from_rgb(4, 5, 6);
        let base = RasterKey::new(&rust, size, ArtFrame::Full, "font-v1", 1);
        let keys = [
            FinalRasterKey::new(
                base.clone(),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&python, size, ArtFrame::Full, "font-v1", 1),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&outline, size, ArtFrame::Full, "font-v1", 1),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&rust, other_size, ArtFrame::Full, "font-v1", 1),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                base.clone(),
                Color::from_rgb(7, 8, 9),
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                base.clone(),
                tint,
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(9, 10, 11),
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                base.clone(),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Alpha,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&rust, size, ArtFrame::Full, "font-v2", 1),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&rust, size, ArtFrame::Full, "font-v1", 2),
                tint,
                Color::from_rgb(60, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
            FinalRasterKey::new(
                base.clone(),
                tint,
                Color::from_rgb(61, 130, 230),
                background,
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            ),
        ];

        assert_eq!(keys.iter().collect::<std::collections::BTreeSet<_>>().len(), keys.len());
    }

    #[test]
    fn a_request_moves_through_queued_rendering_and_ready() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        let request = cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        assert!(request.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Queued { .. })));

        let request_id = request_id(&cache, &key);
        let started = cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        assert!(started.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Rendering { .. })));

        let finished = cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });
        assert!(finished.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Ready { .. })));
        assert_eq!(cache.final_pixel_count(), 1);
    }

    #[test]
    fn invalid_cache_transitions_are_rejected() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        let missing =
            cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id: 1 });
        assert_eq!(missing.reason(), TransitionReason::InvalidTransition);

        let wrong_coverage =
            cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(16, 16) });
        assert_eq!(wrong_coverage.reason(), TransitionReason::InvalidTransition);

        let mismatched = cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe: IconRecipe::ProceduralFile {
                extension: "rs".to_owned(),
                category: crate::icons::FileCategory::Code,
            },
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        assert_eq!(mismatched.reason(), TransitionReason::InvalidTransition);

        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let wrong_id =
            cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id: 99 });
        assert_eq!(wrong_id.reason(), TransitionReason::InvalidTransition);

        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        let wrong_size = cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(16, 16),
        });
        assert_eq!(wrong_size.reason(), TransitionReason::InvalidTransition);
        assert_eq!(cache.final_pixel_count(), 0);
    }

    #[test]
    fn invalidation_events_keep_coverage_and_follow_generation_order() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(32, 32) });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key,
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });

        let invalidated = cache.transition(IconEvent::Invalidate { generation: 1 });
        assert!(invalidated.changed());
        assert_eq!(cache.generation(), 1);
        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 0);

        let stale = cache.transition(IconEvent::ThemeChanged { generation: 0, changed_colors: Vec::new() });
        assert_eq!(stale.reason(), TransitionReason::StaleGeneration);
        let resized = cache.transition(IconEvent::PixelSizeChanged { generation: 2 });
        assert!(resized.changed());
        assert_eq!(cache.coverage_count(), 1);
        let icon_resized = cache.transition(IconEvent::IconSizeChanged { generation: 3 });
        assert!(icon_resized.changed());
        assert_eq!(cache.generation(), 3);
    }

    #[test]
    fn a_final_pixel_hit_reuses_the_cached_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        for _ in 0..2 {
            cache.transition(IconEvent::Request {
                key: key.clone(),
                recipe: recipe.clone(),
                pixel_box,
                tint: Color::from_rgb(1, 2, 3),
                accent: Color::from_rgb(60, 130, 230),
                background: Color::from_rgb(4, 5, 6),
                transparency: RasterTransparency::Flatten,
                look: IconEffectLook::Off,
                generation: 0,
            });
            if let Some(super::CacheRecord::Queued { request }) = cache.record(&record_key) {
                let request_id = request.request_id();
                cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
                cache.transition(IconEvent::RenderFinished {
                    key: record_key.clone(),
                    generation: 0,
                    request_id,
                    pixels: pixels(32, 32),
                });
            }
        }

        assert_eq!(cache.final_pixel_count(), 1);
        assert_eq!(cache.diagnostics().cache_hits(), 1);
        assert_eq!(cache.diagnostics().cache_misses(), 1);
    }

    #[test]
    fn cache_bounds_are_enforced() {
        let mut cache = IconCache::new(2);
        let recipe = recipe();
        for width in [32, 33, 34] {
            let size = PixelBox::new(width, 32).expect("the size should be valid");
            let key = key(&recipe, size);
            cache.transition(IconEvent::CoverageReady { key, coverage: Coverage::test_fixture(width, 32) });
        }

        assert_eq!(cache.coverage_count(), 2);
        assert_eq!(cache.diagnostics().evictions(), 1);
    }

    #[test]
    fn the_final_pixel_cache_is_bounded() {
        let mut cache = IconCache::new(2);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);

        for tint in [Color::from_rgb(1, 2, 3), Color::from_rgb(4, 5, 6), Color::from_rgb(7, 8, 9)] {
            let record = FinalRasterKey::new(
                key.clone(),
                tint,
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(10, 11, 12),
                RasterTransparency::Flatten,
                IconEffectLook::Off,
                1,
            );
            cache.transition(IconEvent::Request {
                key: key.clone(),
                recipe: recipe.clone(),
                pixel_box,
                tint,
                accent: Color::from_rgb(60, 130, 230),
                background: Color::from_rgb(10, 11, 12),
                transparency: RasterTransparency::Flatten,
                look: IconEffectLook::Off,
                generation: 0,
            });
            let request_id = request_id_for(&cache, &record);
            cache.transition(IconEvent::RenderStarted { key: record.clone(), generation: 0, request_id });
            cache.transition(IconEvent::RenderFinished {
                key: record,
                generation: 0,
                request_id,
                pixels: pixels(32, 32),
            });
        }

        assert_eq!(cache.final_pixel_count(), 2);
        // The record and final-pixel caches share the bound, so both evict.
        assert!(cache.diagnostics().evictions() >= 1);
    }

    #[test]
    fn one_shared_byte_budget_bounds_every_icon_cache_layer() {
        let mut cache = IconCache::with_budget(8, 300);
        let recipe = recipe();
        let pixel_box = PixelBox::new(8, 8).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CoverageReady { key: key.clone(), coverage: Coverage::test_fixture(8, 8) });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id_for(&cache, &record_key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key,
            generation: 0,
            request_id,
            pixels: pixels(8, 8),
        });

        assert!(cache.memory_bytes() <= 300, "the layers share one byte budget: {}", cache.memory_bytes());
        assert!(cache.diagnostics().evictions() > 0, "trimming evicted a layer entry");
    }

    #[test]
    fn a_ready_record_shares_one_buffer_with_the_final_pixel_cache() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            accent: Color::from_rgb(60, 130, 230),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            look: IconEffectLook::Off,
            generation: 0,
        });
        let request_id = request_id_for(&cache, &record_key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });

        let final_address =
            std::ptr::from_ref(cache.final_pixels(&record_key).expect("the final cache holds the same pixels")).addr();
        let ready_address = std::ptr::from_ref(
            cache
                .record(&record_key)
                .and_then(super::CacheRecord::ready_pixels)
                .expect("the ready record holds pixels"),
        )
        .addr();
        assert_eq!(ready_address, final_address, "the record and the cache share one buffer instead of duplicating it");
    }
}
