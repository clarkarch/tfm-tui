//! Pure runtime rasterization for glyph and procedural icon recipes.

mod alpha;
mod badge;
mod effect;
mod errors;
mod mask;
mod palette;
mod pixels;
mod rasterizer;

#[cfg(test)]
use alpha::{alpha_bounds, crop_alpha, fit_dimensions, glyph_art_box, procedural_art_box, resample_alpha};
pub use errors::RasterError;
pub use pixels::{Coverage, PixelBox, RgbaPixels};
pub use rasterizer::{Rasterizer, procedural_badge_text};

fn pixel_float(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests {
    use super::{
        Coverage, PixelBox, Rasterizer, alpha_bounds, crop_alpha, fit_dimensions, glyph_art_box, procedural_art_box,
        procedural_badge_text, resample_alpha,
    };
    use crate::icons::catalog::Catalog;
    use crate::icons::effect::{ArtFrame, IconEffectLook};
    use crate::icons::glyph::BundledFont;
    use crate::icons::{IconRecipe, RasterTransparency};
    use crate::theme::Color;

    fn no_effect() -> IconEffectLook {
        IconEffectLook::Off
    }

    fn rasterizer() -> Rasterizer {
        Rasterizer::new(BundledFont::load().expect("the bundled font should load"))
    }

    fn rust_recipe() -> IconRecipe {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist");
        IconRecipe::Glyph {
            role: role.clone(),
            codepoint: catalog.glyph(role).expect("the Rust glyph should exist").filled(),
            style: crate::icons::IconStyle::Filled,
        }
    }

    #[test]
    fn shading_a_copy_darkens_rgb_and_keeps_alpha() {
        let pixels = super::RgbaPixels::from_rgba(1, 1, vec![200, 100, 50, 128]).expect("the pixel is valid");

        let dim = pixels.shaded(51);

        assert_eq!(dim.bytes(), &[40, 20, 10, 128], "each channel follows the same rounded factor");
        assert_eq!(pixels.shaded(255).bytes(), pixels.bytes(), "full remaining is unchanged");
    }

    #[test]
    fn a_glyph_produces_nonzero_coverage() {
        let coverage = rasterizer()
            .coverage(&rust_recipe(), PixelBox::new(32, 32).expect("the size should be valid"), ArtFrame::Full)
            .expect("the glyph should rasterize");

        assert!(!coverage.is_empty());
        assert_eq!(coverage.width(), 32);
        assert_eq!(coverage.height(), 32);
    }

    #[test]
    fn normalized_art_stays_in_the_optical_box_and_keeps_its_aspect_ratio() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(64, 32).expect("the size should be valid");
        let recipe = rust_recipe();
        let IconRecipe::Glyph { codepoint, .. } = recipe else {
            panic!("the Rust recipe should be a glyph");
        };
        let coverage = rasterizer.coverage(&recipe, pixel_box, ArtFrame::Full).expect("the glyph should rasterize");
        let bounds =
            alpha_bounds(coverage.alpha(), coverage.width(), coverage.height()).expect("the glyph should be visible");
        let art = glyph_art_box(pixel_box, ArtFrame::Full);
        let (art_width, art_height) = (art.width, art.height);
        assert!(bounds.x >= pixel_box.width.saturating_sub(art_width) / 2);
        assert!(bounds.y >= pixel_box.height.saturating_sub(art_height) / 2);
        assert!(bounds.x.saturating_add(bounds.width) <= pixel_box.width - (pixel_box.width - art_width) / 2);
        assert!(bounds.y.saturating_add(bounds.height) <= pixel_box.height - (pixel_box.height - art_height) / 2);

        let raster_em = art_width.max(art_height).saturating_mul(4);
        let bitmap = rasterizer
            .font
            .rasterize(codepoint, f32::from(u16::try_from(raster_em).unwrap_or(u16::MAX)))
            .expect("the source glyph should rasterize");
        let (_, source_width, source_height) = crop_alpha(&bitmap).expect("the source glyph should be visible");
        let source_ratio = f64::from(source_width) / f64::from(source_height);
        let normalized_ratio = f64::from(bounds.width) / f64::from(bounds.height);
        assert!((source_ratio - normalized_ratio).abs() < 0.08);
    }

    #[test]
    fn area_resampling_antialiases_a_fractional_edge() {
        let mut source = vec![0_u8; 9 * 4];
        for row in source.as_chunks_mut::<9>().0.iter_mut() {
            row[..5].fill(255);
        }

        let scaled = resample_alpha(&source, 9, 4, 4, 4).expect("the alpha buffer should resample");

        assert!(scaled.iter().any(|alpha| *alpha > 0 && *alpha < 255));
        assert!(scaled[2] > 0 && scaled[2] < 255);
    }

    #[test]
    fn a_small_glyph_keeps_antialiased_edge_coverage() {
        let coverage = rasterizer()
            .coverage(&rust_recipe(), PixelBox::new(16, 16).expect("the size should be valid"), ArtFrame::Full)
            .expect("the glyph should rasterize");
        let partial = coverage.alpha().iter().filter(|alpha| **alpha > 0 && **alpha < 255).count();

        assert!(partial >= 8, "the glyph should keep smooth antialiased edges");
    }

    #[test]
    fn dimension_fitting_preserves_aspect_ratio() {
        assert_eq!(fit_dimensions(100, 50, 32, 32), (32, 16));
        assert_eq!(fit_dimensions(50, 100, 32, 32), (16, 32));
    }

    #[test]
    fn tint_changes_rgb_without_changing_alpha() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let first = rasterizer
            .rasterize(
                &rust_recipe(),
                pixel_box,
                Color::from_rgb(200, 40, 20),
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Alpha,
                no_effect(),
            )
            .expect("the glyph should rasterize");
        let second = rasterizer
            .rasterize(
                &rust_recipe(),
                pixel_box,
                Color::from_rgb(20, 180, 220),
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Alpha,
                no_effect(),
            )
            .expect("the glyph should rasterize");

        let (first_pixels, _) = first.bytes().as_chunks::<4>();
        let (second_pixels, _) = second.bytes().as_chunks::<4>();
        let visible_pairs =
            first_pixels.iter().zip(second_pixels).filter(|(first_pixel, _)| first_pixel[3] > 0).collect::<Vec<_>>();
        assert!(!visible_pairs.is_empty(), "the glyph should have visible pixels");
        for (first_pixel, second_pixel) in visible_pairs {
            let [first_red, first_green, first_blue, first_alpha] = *first_pixel;
            let [second_red, second_green, second_blue, second_alpha] = *second_pixel;
            assert_eq!(first_alpha, second_alpha);
            assert_ne!([first_red, first_green, first_blue], [second_red, second_green, second_blue]);
        }
    }

    #[test]
    fn flattening_removes_transparency() {
        let pixels = rasterizer()
            .rasterize(
                &rust_recipe(),
                PixelBox::new(32, 32).expect("the size should be valid"),
                Color::from_rgb(200, 40, 20),
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Flatten,
                no_effect(),
            )
            .expect("the glyph should rasterize");

        assert!(pixels.bytes().as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn flattening_pixels_composites_over_the_background() {
        let pixels = super::RgbaPixels::from_rgba(3, 1, vec![0, 0, 0, 0, 200, 40, 20, 255, 200, 40, 20, 128])
            .expect("the pixels are valid");

        let flattened = pixels.flattened(Color::from_rgb(10, 20, 30));

        assert_eq!(
            flattened.bytes(),
            &[10, 20, 30, 255, 200, 40, 20, 255, 105, 30, 25, 255],
            "transparent pixels take the backdrop, opaque pixels stay, partial pixels blend"
        );
        let over_none = pixels.flattened(Color::from_rgb(10, 20, 30));
        assert!(over_none.bytes().as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn straight_alpha_keeps_transparent_pixels_transparent() {
        let pixels = rasterizer()
            .rasterize(
                &rust_recipe(),
                PixelBox::new(32, 32).expect("the size should be valid"),
                Color::from_rgb(200, 40, 20),
                Color::from_rgb(60, 130, 230),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Alpha,
                no_effect(),
            )
            .expect("the glyph should rasterize");

        assert!(pixels.bytes().as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.bytes().as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn a_procedural_icon_always_produces_pixels() {
        let rasterizer = rasterizer();
        for (width, height) in [(1, 1), (2, 2), (32, 32)] {
            let coverage = rasterizer
                .coverage(
                    &IconRecipe::ProceduralFile {
                        extension: "weird".to_owned(),
                        category: crate::icons::FileCategory::Generic,
                    },
                    PixelBox::new(width, height).expect("the size should be valid"),
                    ArtFrame::Full,
                )
                .expect("the procedural icon should rasterize");

            assert!(!coverage.is_empty(), "the {width} by {height} icon should be visible");
        }
    }

    #[test]
    fn a_procedural_category_changes_the_badge_treatment() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let generic = rasterizer
            .coverage(
                &IconRecipe::ProceduralFile {
                    extension: "xyz".to_owned(),
                    category: crate::icons::FileCategory::Generic,
                },
                pixel_box,
                ArtFrame::Full,
            )
            .expect("the generic procedural icon should rasterize");
        let image = rasterizer
            .coverage(
                &IconRecipe::ProceduralFile {
                    extension: "xyz".to_owned(),
                    category: crate::icons::FileCategory::Image,
                },
                pixel_box,
                ArtFrame::Full,
            )
            .expect("the image procedural icon should rasterize");

        assert_ne!(generic.alpha(), image.alpha());
    }

    #[test]
    fn procedural_badges_have_at_most_three_characters() {
        assert_eq!(procedural_badge_text("extension"), "EXT");
        assert_eq!(procedural_badge_text("rs"), "RS");
        assert_eq!(procedural_badge_text(""), "?");
    }

    #[test]
    fn effect_frame_insets_glyph_and_procedural_art_inside_the_inner_box() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(48, 32).expect("the size should be valid");
        let glyph_full = rasterizer.coverage(&rust_recipe(), pixel_box, ArtFrame::Full).expect("glyph");
        let glyph_inset = rasterizer.coverage(&rust_recipe(), pixel_box, ArtFrame::EffectInset).expect("glyph");
        let glyph_bounds =
            alpha_bounds(glyph_inset.alpha(), glyph_inset.width(), glyph_inset.height()).expect("visible");
        let inner = glyph_art_box(pixel_box, ArtFrame::EffectInset);
        assert!(glyph_bounds.x >= inner.x);
        assert!(glyph_bounds.y >= inner.y);
        assert!(glyph_bounds.x + glyph_bounds.width <= inner.x + inner.width);
        assert!(glyph_bounds.y + glyph_bounds.height <= inner.y + inner.height);
        assert_ne!(glyph_full.alpha(), glyph_inset.alpha());

        let procedural =
            IconRecipe::ProceduralFile { extension: "rs".to_owned(), category: crate::icons::FileCategory::Code };
        let full = rasterizer.coverage(&procedural, pixel_box, ArtFrame::Full).expect("procedural");
        let inset = rasterizer.coverage(&procedural, pixel_box, ArtFrame::EffectInset).expect("procedural");
        let bounds = alpha_bounds(inset.alpha(), inset.width(), inset.height()).expect("visible");
        let inner = procedural_art_box(pixel_box, ArtFrame::EffectInset);
        assert!(bounds.x >= inner.x);
        assert!(bounds.y >= inner.y);
        assert!(bounds.x + bounds.width <= inner.x + inner.width);
        assert!(bounds.y + bounds.height <= inner.y + inner.height);
        assert!(bounds.x > 0 || bounds.y > 0, "the inset art is centered inside the slot");
        assert_ne!(full.alpha(), inset.alpha());
        let full_procedural = rasterizer.coverage(&procedural, pixel_box, ArtFrame::Full).expect("procedural");
        assert_eq!(full.alpha(), full_procedural.alpha(), "full frame is stable");
    }

    #[test]
    fn normalized_coverage_stays_inside_the_canvas() {
        let coverage: Coverage = rasterizer()
            .coverage(&rust_recipe(), PixelBox::new(48, 32).expect("the size should be valid"), ArtFrame::Full)
            .expect("the glyph should rasterize");

        assert_eq!(coverage.alpha().len(), 48 * 32);
    }
}
