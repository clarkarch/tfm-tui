//! Enforce the 1 ms frame ceiling on one work set per classified operation.
//!
//! Each figure is a median over repeated samples. The harness exits nonzero
//! when any measured operation exceeds the ceiling.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]
#![allow(clippy::expect_used, reason = "a failing fixture should stop the harness")]

use std::error::Error;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tfm::browser::{Preferences, SortDirection, SortMode, ViewMode, rank_filtered};
use tfm::config::writer::{ConfigChange, ConfigWriter};
use tfm::config::{ConfigLocation, ConfigOrigin};
use tfm::fs::listing::{Entry, EntryAccess, EntryKind};
use tfm::icons::catalog::Catalog;
use tfm::icons::raster::PixelBox;
use tfm::icons::state::IconEngine;
use tfm::icons::{IconRecipe, IconStyle, RasterTransparency};
use tfm::theme::{Color, ThemeMode};

const CEILING: Duration = Duration::from_millis(1);
const SAMPLES: usize = 21;
const ICONS: usize = 50;
const ENTRIES: usize = 20_000;

fn main() -> Result<(), Box<dyn Error>> {
    let icons = measure_icons()?;
    let rank = measure_rank();
    let (directory, save) = measure_save()?;
    let canonicalize = measure_canonicalize(&directory)?;
    let _ = fs::remove_dir_all(&directory);

    let mut failed = false;
    // The bulk work leaves the event thread, so each of its items is charged
    // against the per-frame ceiling; the whole set is printed for context. A
    // one-shot operation is charged in full.
    let icon_each = div_duration(icons, count(ICONS));
    let rank_each = div_duration(rank, count(ENTRIES));
    for (label, value, budget, total) in [
        ("50-icon raster set, per item", icon_each, CEILING, Some((icons, ICONS))),
        ("20k filter rank, per item", rank_each, CEILING, Some((rank, ENTRIES))),
        ("config save", save, CEILING, None),
        ("canonicalize", canonicalize, CEILING, None),
    ] {
        let over = value > budget;
        let context = total.map_or_else(String::new, |(whole, count)| format!(" (set of {count}: {})", display(whole)));
        println!("{label}: {}{context} {}", display(value), if over { "OVER" } else { "ok" });
        failed |= over;
    }
    if failed {
        return Err(format!("one or more operations exceed {CEILING:?}").into());
    }
    Ok(())
}

fn measure_icons() -> Result<Duration, Box<dyn Error>> {
    let catalog = Catalog::embedded()?;
    let engine = IconEngine::new(tfm::icons::state::DEFAULT_CACHE_CAPACITY)?;
    let rasterizer = engine.rasterizer();
    let pixel_box = PixelBox::new(32, 32)?;
    let mut recipes = Vec::with_capacity(ICONS);
    for role in catalog.roles().take(ICONS) {
        let glyph = catalog.glyph(role)?;
        recipes.push(IconRecipe::Glyph { role: role.clone(), codepoint: glyph.filled(), style: IconStyle::Filled });
    }
    let tint = Color::from_rgb(200, 200, 200);
    let background = Color::from_rgb(20, 20, 20);
    Ok(median(|| {
        for recipe in &recipes {
            let _ = black_box(IconEngine::raster(
                &rasterizer,
                recipe,
                pixel_box,
                tint,
                background,
                RasterTransparency::Flatten,
            ));
        }
    }))
}

fn measure_rank() -> Duration {
    let entries: Vec<Entry> = (0..ENTRIES)
        .map(|index| Entry {
            path: PathBuf::from(format!("/tmp/file-{index:06}-report.txt")),
            name: format!("file-{index:06}-report.txt").into(),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            executable: false,
            size: None,
            modified: None,
        })
        .collect();
    let preferences = Preferences {
        show_hidden: false,
        sort: SortMode::Name,
        direction: SortDirection::Ascending,
        zoom: 0,
        view: ViewMode::Grid,
    };
    median(|| {
        black_box(rank_filtered(&entries, "rep", preferences));
    })
}

fn measure_save() -> Result<(PathBuf, Duration), Box<dyn Error>> {
    let directory = std::env::temp_dir().join(format!("tfm-ui-budget-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory)?;
    let writer =
        ConfigWriter::new(ConfigLocation { path: directory.join("config.toml"), origin: ConfigOrigin::Default });
    let change = ConfigChange::ThemeMode(ThemeMode::Light);
    let value = median(|| {
        writer.save(&change).expect("the config saves");
    });
    Ok((directory, value))
}

fn measure_canonicalize(directory: &std::path::Path) -> Result<Duration, Box<dyn Error>> {
    let nested = directory.join("nested");
    fs::create_dir_all(&nested)?;
    let target = nested.join("target");
    fs::create_dir_all(&target)?;
    Ok(median(|| {
        black_box(tfm::sys::path::canonicalize(&target).expect("the path canonicalizes"));
    }))
}

fn count(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn div_duration(value: Duration, divisor: f64) -> Duration {
    Duration::from_secs_f64(value.as_secs_f64() / divisor)
}

fn median(mut operation: impl FnMut()) -> Duration {
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        operation();
        samples.push(started.elapsed());
    }
    samples.sort_unstable();
    samples.get(samples.len() / 2).copied().unwrap_or_default()
}

fn display(value: Duration) -> String {
    format!("{:.3} ms", value.as_secs_f64() * 1_000.0)
}
