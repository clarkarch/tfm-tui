//! Measure the runtime icon rasterizer and its bounded caches.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use std::error::Error;
use std::io;
use std::time::{Duration, Instant};
use tfm::icons::catalog::Catalog;
use tfm::icons::disk::IconDiskTier;
use tfm::icons::glyph::BundledFont;
use tfm::icons::raster::{PixelBox, Rasterizer};
use tfm::icons::state::{IconEngine, RENDERER_VERSION, RasterKey};
use tfm::icons::{IconRecipe, IconStyle, IconTransparency, RasterTransparency};
use tfm::theme::Color;

const SAMPLES: usize = 31;
const CACHED_LOOKUPS: usize = 100;
const VISIBLE_ICONS: usize = 50;
const GLYPH_LIMIT: Duration = Duration::from_millis(2);
const CACHED_LOOKUP_LIMIT: Duration = Duration::from_micros(100);
const VISIBLE_SET_LIMIT: Duration = Duration::from_millis(100);
const COLD_READ_LIMIT: Duration = Duration::from_micros(150);
const COLD_RASTER_50_REFERENCE: Duration = Duration::from_micros(4_892);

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
    let disk = measure_disk(&catalog, &rasterizer, pixel_box)?;

    let glyph_median = median(&glyph_samples);
    let procedural_median = median(&procedural_samples);
    let cached_median = median(&cached);
    println!("uncached glyph raster median: {}", display_duration(glyph_median));
    println!("uncached procedural raster median: {}", display_duration(procedural_median));
    println!("cached final-pixel lookup median: {}", display_duration(cached_median));
    println!("visible set of {VISIBLE_ICONS} icons: {}", display_duration(visible));
    println!("icon disk cold read median: {}", display_duration(disk.cold_read));
    println!("icon disk warm read median: {}", display_duration(disk.warm_read));
    println!("icon disk cold raster of {VISIBLE_ICONS} icons: {}", display_duration(disk.cold_write_burst));
    println!("icon disk restore of {VISIBLE_ICONS} icons: {}", display_duration(disk.restore));
    println!(
        "restore vs the 4.892 ms cold raster: {:.2}%",
        disk.restore.as_secs_f64() / COLD_RASTER_50_REFERENCE.as_secs_f64() * 100.0
    );

    enforce_limit("uncached glyph raster", glyph_median, GLYPH_LIMIT)?;
    enforce_limit("cached final-pixel lookup", cached_median, CACHED_LOOKUP_LIMIT)?;
    enforce_limit("visible icon set", visible, VISIBLE_SET_LIMIT)?;
    enforce_limit("icon disk cold read", disk.cold_read, COLD_READ_LIMIT)?;
    enforce_limit("icon disk restore", disk.restore, VISIBLE_SET_LIMIT)?;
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

struct DiskSamples {
    cold_read: Duration,
    warm_read: Duration,
    cold_write_burst: Duration,
    restore: Duration,
}

fn measure_disk(
    catalog: &Catalog,
    rasterizer: &Rasterizer,
    pixel_box: PixelBox,
) -> Result<DiskSamples, Box<dyn Error>> {
    let root = std::env::temp_dir().join(format!("tfm-icon-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let tier = IconDiskTier::open(root.clone())?;
    let mut entries = Vec::with_capacity(VISIBLE_ICONS);
    for role in catalog.roles().take(VISIBLE_ICONS) {
        let definition = catalog.glyph(role)?;
        let recipe = IconRecipe::Glyph { role: role.clone(), codepoint: definition.filled(), style: IconStyle::Filled };
        let key = RasterKey::new(&recipe, pixel_box, tfm::icons::glyph::BUNDLED_FONT_CACHE_SALT, RENDERER_VERSION);
        let coverage = rasterizer.coverage(&recipe, pixel_box)?;
        entries.push((key, coverage));
    }

    // One burst of writes includes the per-entry fsync cost.
    let started = Instant::now();
    for (key, coverage) in &entries {
        tier.write_coverage(key, coverage)?;
    }
    let cold_write_burst = started.elapsed();

    let mut cold = Vec::with_capacity(SAMPLES);
    for (key, _) in &entries {
        let started = Instant::now();
        let coverage = tier.read_coverage(key)?.ok_or_else(|| io::Error::other("the entry reads"))?;
        let _ = rasterizer.finalize(
            coverage,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            RasterTransparency::Flatten,
        )?;
        cold.push(started.elapsed());
    }

    let mut warm = Vec::with_capacity(SAMPLES);
    for (key, _) in &entries {
        let started = Instant::now();
        let coverage = tier.read_coverage(key)?.ok_or_else(|| io::Error::other("the entry reads"))?;
        let _ = rasterizer.finalize(
            coverage,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            RasterTransparency::Flatten,
        )?;
        warm.push(started.elapsed());
    }

    let started = Instant::now();
    for (key, _) in &entries {
        let coverage = tier.read_coverage(key)?.ok_or_else(|| io::Error::other("the entry reads"))?;
        let _ = rasterizer.finalize(
            coverage,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            RasterTransparency::Flatten,
        )?;
    }
    let restore = started.elapsed();
    let _ = std::fs::remove_dir_all(&root);

    Ok(DiskSamples { cold_read: median(&cold), warm_read: median(&warm), cold_write_burst, restore })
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
