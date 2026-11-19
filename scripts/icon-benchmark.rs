//! Measure the runtime icon rasterizer and its bounded caches.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use std::error::Error;
use std::io;
use std::time::{Duration, Instant};
use tfm::icons::catalog::Catalog;
use tfm::icons::glyph::BundledFont;
use tfm::icons::raster::{PixelBox, Rasterizer};
use tfm::icons::state::IconEngine;
use tfm::icons::{IconRecipe, IconStyle, IconTransparency, RasterTransparency};
use tfm::theme::Color;

const SAMPLES: usize = 31;
const CACHED_LOOKUPS: usize = 100;
const VISIBLE_ICONS: usize = 50;
const GLYPH_LIMIT: Duration = Duration::from_millis(2);
const CACHED_LOOKUP_LIMIT: Duration = Duration::from_micros(100);
const VISIBLE_SET_LIMIT: Duration = Duration::from_millis(100);

fn main() -> Result<(), Box<dyn Error>> {
    let catalog = Catalog::embedded()?;
    let rasterizer = Rasterizer::new(BundledFont::load()?);
    let pixel_box = PixelBox::new(32, 32)?;
    let glyph = glyph_recipe(&catalog, "language-rust")?;
    let procedural =
        IconRecipe::ProceduralFile { extension: "unmapped".to_owned(), category: tfm::icons::FileCategory::Generic };

    let glyph_samples = measure_uncached(&rasterizer, &glyph, pixel_box)?;
    let procedural_samples = measure_uncached(&rasterizer, &procedural, pixel_box)?;
    let cached = measure_cached(&glyph, pixel_box)?;
    let visible = measure_visible(&catalog, pixel_box)?;

    let glyph_median = median(&glyph_samples);
    let procedural_median = median(&procedural_samples);
    let cached_median = median(&cached);
    println!("uncached glyph raster median: {}", display_duration(glyph_median));
    println!("uncached procedural raster median: {}", display_duration(procedural_median));
    println!("cached final-pixel lookup median: {}", display_duration(cached_median));
    println!("visible set of {VISIBLE_ICONS} icons: {}", display_duration(visible));

    enforce_limit("uncached glyph raster", glyph_median, GLYPH_LIMIT)?;
    enforce_limit("cached final-pixel lookup", cached_median, CACHED_LOOKUP_LIMIT)?;
    enforce_limit("visible icon set", visible, VISIBLE_SET_LIMIT)?;
    Ok(())
}

fn measure_uncached(
    rasterizer: &Rasterizer,
    recipe: &IconRecipe,
    pixel_box: PixelBox,
) -> Result<Vec<Duration>, Box<dyn Error>> {
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        let _ = rasterizer.rasterize(
            recipe,
            pixel_box,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            RasterTransparency::Flatten,
        )?;
        samples.push(started.elapsed());
    }
    Ok(samples)
}

fn measure_cached(recipe: &IconRecipe, pixel_box: PixelBox) -> Result<Vec<Duration>, Box<dyn Error>> {
    let mut engine = IconEngine::new(512)?;
    let _ = engine.render(
        recipe,
        pixel_box,
        Color::from_rgb(200, 200, 200),
        Color::from_rgb(20, 20, 20),
        IconTransparency::Flatten,
        false,
    )?;

    let mut samples = Vec::with_capacity(CACHED_LOOKUPS);
    for _ in 0..CACHED_LOOKUPS {
        let started = Instant::now();
        let _ = engine.render(
            recipe,
            pixel_box,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            IconTransparency::Flatten,
            false,
        )?;
        samples.push(started.elapsed());
    }
    Ok(samples)
}

fn measure_visible(catalog: &Catalog, pixel_box: PixelBox) -> Result<Duration, Box<dyn Error>> {
    let mut engine = IconEngine::new(512)?;
    let mut recipes = Vec::with_capacity(VISIBLE_ICONS);
    for role in catalog.roles().take(VISIBLE_ICONS) {
        let definition = catalog.glyph(role)?;
        recipes.push(IconRecipe::Glyph {
            role: role.clone(),
            codepoint: definition.filled(),
            style: IconStyle::Filled,
        });
    }
    if recipes.len() != VISIBLE_ICONS {
        return Err(io::Error::other("the catalog does not contain enough visible icons").into());
    }

    let started = Instant::now();
    for recipe in &recipes {
        let _ = engine.render(
            recipe,
            pixel_box,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            IconTransparency::Flatten,
            false,
        )?;
    }
    Ok(started.elapsed())
}

fn glyph_recipe(catalog: &Catalog, id: &str) -> Result<IconRecipe, Box<dyn Error>> {
    let role = catalog.role(id)?;
    let definition = catalog.glyph(role)?;
    Ok(IconRecipe::Glyph { role: role.clone(), codepoint: definition.filled(), style: IconStyle::Filled })
}

fn median(samples: &[Duration]) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        let left = sorted.get(middle.saturating_sub(1)).copied().unwrap_or_default();
        let right = sorted.get(middle).copied().unwrap_or_default();
        left.saturating_add(right) / 2
    } else {
        sorted.get(middle).copied().unwrap_or_default()
    }
}

fn display_duration(duration: Duration) -> String {
    format!("{:.3} ms", duration.as_secs_f64() * 1_000.0)
}

fn enforce_limit(label: &str, measured: Duration, limit: Duration) -> Result<(), Box<dyn Error>> {
    if measured > limit {
        return Err(io::Error::other(format!("{label} took {measured:?}, above the {limit:?} target")).into());
    }
    Ok(())
}
