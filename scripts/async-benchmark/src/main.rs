//! Compare a sync `rustix` plus `rayon` design with a `tokio::fs` design.
//!
//! The claim under test: per-entry blocking-pool dispatches cost more than
//! direct syscalls, while rayon stays cheaper than a blocking pool for CPU
//! work. Every sample records context switches and thread count, because wall
//! time alone hides the dispatches.
//!
//! Modes:
//!
//! - `listing <root> <entries> <on|off> <samples> <warmups>`
//! - `decode <dir> <images> <samples> <warmups>`
//! - `dispatch <count> <samples> <warmups>`

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a throwaway harness prints its table"
)]

use rayon::prelude::*;
use rustix::fd::OwnedFd;
use rustix::fs::{AtFlags, Mode, OFlags, RawDir};
use std::error::Error;
use std::ffi::{CStr, CString, OsStr};
use std::fs;
use std::hint::black_box;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

type BenchResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const BUFFER_SIZE: usize = 32 * 1024;

#[derive(Debug, Default, Clone, Copy)]
struct Report {
    entries: u64,
    bytes: u64,
}

#[derive(Debug, Default, Clone, Copy)]
struct ProcCounters {
    voluntary: u64,
    involuntary: u64,
    threads: u64,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    took: Duration,
    voluntary: u64,
    involuntary: u64,
    threads: u64,
}

type Method = (&'static str, fn(&Path, bool) -> BenchResult<Report>);

fn workers() -> usize {
    std::thread::available_parallelism().map_or(2, std::num::NonZero::get).clamp(1, 8)
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers())
            .thread_name("bench-tokio")
            .enable_all()
            .build()
            .expect("start the benchmark runtime")
    })
}

fn pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(workers()).build().expect("start the rayon pool"))
}

fn io_error(error: rustix::io::Errno) -> io::Error {
    io::Error::from_raw_os_error(error.raw_os_error())
}

fn open_directory(root: &Path) -> BenchResult<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    Ok(rustix::fs::open(root, flags, Mode::empty()).map_err(io_error)?)
}

fn is_dot(name: &CStr) -> bool {
    matches!(name.to_bytes(), b"." | b"..")
}

fn stat_size(fd: &OwnedFd, name: &CStr) -> BenchResult<u64> {
    let stat = rustix::fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io_error)?;
    u64::try_from(stat.st_size).map_err(|error| io::Error::other(error.to_string()).into())
}

/// Read the directory once, in raw batches, into owned names.
fn read_names(root: &Path) -> BenchResult<Vec<CString>> {
    let fd = open_directory(root)?;
    let mut buffer = Vec::<u8>::with_capacity(BUFFER_SIZE);
    let mut names = Vec::new();
    loop {
        let mut retry = false;
        {
            let mut iterator = RawDir::new(&fd, buffer.spare_capacity_mut());
            while let Some(result) = iterator.next() {
                let entry = match result {
                    Ok(entry) => entry,
                    Err(rustix::io::Errno::INVAL) => {
                        retry = true;
                        break;
                    }
                    Err(error) => return Err(io_error(error).into()),
                };
                let name = entry.file_name();
                if is_dot(name) {
                    continue;
                }
                names.push(CString::new(name.to_bytes())?);
            }
        }
        if !retry {
            break;
        }
        buffer.reserve(buffer.capacity().max(8 * 1024));
    }
    Ok(names)
}

fn run_std(root: &Path, metadata: bool) -> BenchResult<Report> {
    let mut report = Report::default();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        report.entries += 1;
        if metadata {
            report.bytes += entry.metadata()?.len();
        }
    }
    Ok(report)
}

fn run_rustix(root: &Path, metadata: bool) -> BenchResult<Report> {
    let fd = open_directory(root)?;
    let mut report = Report::default();
    let mut buffer = Vec::<u8>::with_capacity(BUFFER_SIZE);
    loop {
        let mut retry = false;
        {
            let mut iterator = RawDir::new(&fd, buffer.spare_capacity_mut());
            while let Some(result) = iterator.next() {
                let entry = match result {
                    Ok(entry) => entry,
                    Err(rustix::io::Errno::INVAL) => {
                        retry = true;
                        break;
                    }
                    Err(error) => return Err(io_error(error).into()),
                };
                let name = entry.file_name();
                if is_dot(name) {
                    continue;
                }
                report.entries += 1;
                if metadata {
                    report.bytes += stat_size(&fd, name)?;
                }
            }
        }
        if !retry {
            break;
        }
        buffer.reserve(buffer.capacity().max(8 * 1024));
    }
    Ok(report)
}

/// The current production shape: raw batches plus a stat by full path, and a
/// second follow-up stat for symlinks.
fn run_tfm_today(root: &Path, metadata: bool) -> BenchResult<Report> {
    let fd = open_directory(root)?;
    let mut report = Report::default();
    let mut buffer = Vec::<u8>::with_capacity(BUFFER_SIZE);
    loop {
        let mut retry = false;
        {
            let mut iterator = RawDir::new(&fd, buffer.spare_capacity_mut());
            while let Some(result) = iterator.next() {
                let entry = match result {
                    Ok(entry) => entry,
                    Err(rustix::io::Errno::INVAL) => {
                        retry = true;
                        break;
                    }
                    Err(error) => return Err(io_error(error).into()),
                };
                let name = entry.file_name();
                if is_dot(name) {
                    continue;
                }
                report.entries += 1;
                if metadata {
                    let path = root.join(OsStr::from_bytes(name.to_bytes()));
                    if let Ok(link) = fs::symlink_metadata(&path) {
                        report.bytes += link.len();
                        if link.is_symlink()
                            && let Ok(target) = fs::metadata(&path)
                        {
                            report.bytes += target.len();
                        }
                    }
                }
            }
        }
        if !retry {
            break;
        }
        buffer.reserve(buffer.capacity().max(8 * 1024));
    }
    Ok(report)
}

fn run_rustix_rayon(root: &Path, _metadata: bool) -> BenchResult<Report> {
    let fd = Arc::new(open_directory(root)?);
    let names = read_names(root)?;
    let bytes = pool().install(|| {
        names
            .par_iter()
            .map(|name| {
                let fd = Arc::clone(&fd);
                let name = name.clone();
                stat_size(&fd, &name)
            })
            .try_reduce(|| 0, |left, right| Ok(left + right))
    })?;
    Ok(Report { entries: u64::try_from(names.len())?, bytes })
}

fn run_tokio_fs(root: &Path, metadata: bool) -> BenchResult<Report> {
    runtime().block_on(async {
        let mut report = Report::default();
        let mut iterator = tokio::fs::read_dir(root).await?;
        while let Some(entry) = iterator.next_entry().await? {
            report.entries += 1;
            if metadata {
                report.bytes += entry.metadata().await?.len();
            }
        }
        Ok(report)
    })
}

fn run_tokio_blocking(root: &Path, _metadata: bool) -> BenchResult<Report> {
    runtime().block_on(async {
        let fd = Arc::new(open_directory(root)?);
        let names = read_names(root)?;
        let gate = Arc::new(Semaphore::new(workers()));
        let mut tasks = Vec::with_capacity(names.len());
        for name in &names {
            let permit = Arc::clone(&gate).acquire_owned().await?;
            let fd = Arc::clone(&fd);
            let name = name.clone();
            tasks.push(tokio::spawn(async move {
                let size = tokio::task::spawn_blocking(move || stat_size(&fd, &name)).await?;
                drop(permit);
                size
            }));
        }
        let mut report = Report::default();
        for task in tasks {
            report.bytes += task.await??;
        }
        report.entries = u64::try_from(names.len())?;
        Ok(report)
    })
}

/// One blocking task for the whole directory, so the dispatch cost is paid once.
fn run_tokio_coarse(root: &Path, metadata: bool) -> BenchResult<Report> {
    let root = root.to_owned();
    runtime().block_on(async { Ok(tokio::task::spawn_blocking(move || run_rustix(&root, metadata)).await??) })
}

fn listing_methods(metadata: bool) -> Vec<Method> {
    let mut methods: Vec<Method> = vec![
        ("std::fs::read_dir", run_std),
        ("rustix + path stat (today)", run_tfm_today),
        ("rustix RawDir + statat", run_rustix),
        ("tokio::fs::read_dir", run_tokio_fs),
        ("tokio one coarse task", run_tokio_coarse),
    ];
    if metadata {
        methods.push(("rustix statat + rayon", run_rustix_rayon));
        methods.push(("tokio spawn_blocking", run_tokio_blocking));
    }
    methods
}

fn proc_counters() -> ProcCounters {
    let Ok(text) = fs::read_to_string("/proc/self/status") else {
        return ProcCounters::default();
    };
    let mut counters = ProcCounters::default();
    for line in text.lines() {
        let (label, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.trim().parse::<u64>().unwrap_or(0);
        match label {
            "voluntary_ctxt_switches" => counters.voluntary = value,
            "nonvoluntary_ctxt_switches" => counters.involuntary = value,
            "Threads" => counters.threads = value,
            _ => {}
        }
    }
    counters
}

fn median(samples: &[Sample]) -> Duration {
    let mut values: Vec<Duration> = samples.iter().map(|sample| sample.took).collect();
    values.sort_unstable();
    values[values.len() / 2]
}

fn millis(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1000.0)
}

fn report_table(header: &str, rows: &[(&'static str, Report, Vec<Sample>)]) {
    let fastest = rows
        .iter()
        .map(|(_, _, samples)| median(samples))
        .min()
        .unwrap_or(Duration::ZERO)
        .as_secs_f64()
        .max(f64::EPSILON);
    println!("{header}");
    println!(
        "{:<2} {:<24} {:>8} {:>10} {:>10} {:>10} {:>7.2}x {:>10} {:>9} {:>8}",
        "rk", "method", "entries", "median ms", "min ms", "max ms", "rel", "vctx/run", "ictx/run", "threads"
    );
    for (index, (name, report, samples)) in rows.iter().enumerate() {
        let med = median(samples);
        let min = samples.iter().map(|sample| sample.took).min().unwrap_or_default();
        let max = samples.iter().map(|sample| sample.took).max().unwrap_or_default();
        let voluntary: u64 = samples.iter().map(|sample| sample.voluntary).sum::<u64>() / samples.len() as u64;
        let involuntary: u64 = samples.iter().map(|sample| sample.involuntary).sum::<u64>() / samples.len() as u64;
        let threads = samples.iter().map(|sample| sample.threads).max().unwrap_or(0);
        let rel = if fastest > 0.0 { med.as_secs_f64() / fastest } else { 1.0 };
        println!(
            "{:<2} {:<24} {:>8} {:>10} {:>10} {:>10} {:>7.2}x {:>10} {:>9} {:>8}",
            index + 1,
            name,
            report.entries,
            millis(med),
            millis(min),
            millis(max),
            rel,
            voluntary,
            involuntary,
            threads
        );
    }
}

fn measure_listing(
    methods: &[Method],
    root: &Path,
    metadata: bool,
    samples: usize,
    warmups: usize,
) -> BenchResult<Vec<(&'static str, Report, Vec<Sample>)>> {
    for (_, method) in methods {
        for _ in 0..warmups {
            method(root, metadata)?;
        }
    }
    let mut results: Vec<(&'static str, Report, Vec<Sample>)> =
        methods.iter().map(|(name, _)| (*name, Report::default(), Vec::with_capacity(samples))).collect();
    let mut expected: Option<Report> = None;
    for round in 0..samples {
        for offset in 0..methods.len() {
            let index = (round + offset) % methods.len();
            let (name, method) = methods[index];
            let before = proc_counters();
            let started = Instant::now();
            let report = method(root, metadata)?;
            let took = started.elapsed();
            let after = proc_counters();
            match expected {
                None => expected = Some(report),
                Some(expected)
                    if expected.entries != report.entries || (metadata && expected.bytes != report.bytes) =>
                {
                    return Err(io::Error::other(format!(
                        "{name} disagrees: {} entries, {} bytes against {} entries, {} bytes",
                        report.entries, report.bytes, expected.entries, expected.bytes
                    ))
                    .into());
                }
                Some(_) => {}
            }
            results[index].1 = report;
            results[index].2.push(Sample {
                took,
                voluntary: after.voluntary.saturating_sub(before.voluntary),
                involuntary: after.involuntary.saturating_sub(before.involuntary),
                threads: after.threads,
            });
        }
    }
    Ok(results)
}

fn generate_tree(root: &Path, entries: usize) -> BenchResult<()> {
    if root.is_dir() && fs::read_dir(root)?.count() == entries {
        return Ok(());
    }
    let _ = fs::remove_dir_all(root);
    fs::create_dir_all(root)?;
    for index in 0..entries {
        fs::write(root.join(format!("f{index:06}")), b"x")?;
    }
    Ok(())
}

fn listing(root: &Path, entries: usize, metadata: bool, samples: usize, warmups: usize) -> BenchResult<()> {
    generate_tree(root, entries)?;
    let methods = listing_methods(metadata);
    let header = format!(
        "root: {}\nfilesystem: {}\nentries: {entries}, metadata: {metadata}, workers: {}, samples: {samples}, warmups: {warmups}",
        root.display(),
        filesystem(root),
        workers()
    );
    let mut rows = measure_listing(&methods, root, metadata, samples, warmups)?;
    rows.sort_by_key(|(_, _, samples)| median(samples));
    report_table(&header, &rows);
    println!("peak rss: {} KiB", peak_rss());
    Ok(())
}

fn filesystem(path: &Path) -> String {
    let output = std::process::Command::new("stat").arg("-f").arg("-c").arg("%T").arg(path).output();
    match output {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        _ => "unknown".to_owned(),
    }
}

fn peak_rss() -> u64 {
    let Ok(text) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    text.lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|value| value.trim().split_whitespace().next())
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn generate_images(dir: &Path, count: usize, width: u32, height: u32) -> BenchResult<Vec<PathBuf>> {
    fs::create_dir_all(dir)?;
    let mut paths = Vec::with_capacity(count);
    for index in 0..count {
        let path = dir.join(format!("image{index}-{width}x{height}.jpg"));
        if !path.is_file() {
            let mut image = image::RgbImage::new(width, height);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                let seed = (u64::from(x) * 31 + u64::from(y) * 17 + index as u64) % 251;
                *pixel = image::Rgb([seed as u8, (seed * 3) as u8, (seed * 7) as u8]);
            }
            image.save(&path)?;
        }
        paths.push(path);
    }
    Ok(paths)
}

fn decode_one(path: &Path) -> BenchResult<u64> {
    let image = image::ImageReader::open(path)?.with_guessed_format()?.decode()?;
    let resized = image.resize_exact(400, 400, image::imageops::FilterType::Triangle).to_rgb8();
    Ok(resized.as_raw().iter().map(|byte| u64::from(*byte)).sum())
}

fn run_decode(
    methods: &[(&'static str, fn(&[PathBuf]) -> BenchResult<u64>)],
    paths: &[PathBuf],
    samples: usize,
    warmups: usize,
) -> BenchResult<()> {
    for (_, method) in methods {
        for _ in 0..warmups {
            method(paths)?;
        }
    }
    let mut rows: Vec<(&'static str, Report, Vec<Sample>)> = Vec::new();
    let mut expected = None;
    for (name, method) in methods {
        let mut durations = Vec::with_capacity(samples);
        for _ in 0..samples {
            let before = proc_counters();
            let started = Instant::now();
            let sum = method(paths)?;
            let took = started.elapsed();
            let after = proc_counters();
            match expected {
                None => expected = Some(sum),
                Some(expected) if expected != sum => {
                    return Err(io::Error::other(format!("{name} checksum {sum} against {expected}")).into());
                }
                Some(_) => {}
            }
            durations.push(Sample {
                took,
                voluntary: after.voluntary.saturating_sub(before.voluntary),
                involuntary: after.involuntary.saturating_sub(before.involuntary),
                threads: after.threads,
            });
        }
        let report = Report { entries: u64::try_from(paths.len())?, bytes: 0 };
        rows.push((*name, report, durations));
    }
    rows.sort_by_key(|(_, _, samples)| median(samples));
    let header =
        format!("decode {} images, workers: {}, samples: {samples}, warmups: {warmups}", paths.len(), workers());
    report_table(&header, &rows);
    println!("peak rss: {} KiB", peak_rss());
    Ok(())
}

fn decode(paths: &[PathBuf]) -> BenchResult<u64> {
    paths.iter().try_fold(0, |total, path| Ok(total + decode_one(path)?))
}

fn decode_rayon(paths: &[PathBuf]) -> BenchResult<u64> {
    Ok(pool()
        .install(|| paths.par_iter().map(|path| decode_one(path)).try_reduce(|| 0, |left, right| Ok(left + right)))?)
}

fn decode_tokio(paths: &[PathBuf]) -> BenchResult<u64> {
    runtime().block_on(async {
        let gate = Arc::new(Semaphore::new(workers()));
        let mut tasks = Vec::with_capacity(paths.len());
        for path in paths {
            let permit = Arc::clone(&gate).acquire_owned().await?;
            let path = path.clone();
            tasks.push(tokio::spawn(async move {
                let sum = tokio::task::spawn_blocking(move || decode_one(&path)).await?;
                drop(permit);
                sum
            }));
        }
        let mut total = 0;
        for task in tasks {
            total += task.await??;
        }
        Ok(total)
    })
}

fn dispatch_bench(
    count: usize,
    methods: &[(&'static str, fn(usize) -> BenchResult<u64>)],
    samples: usize,
    warmups: usize,
) -> BenchResult<()> {
    for (_, method) in methods {
        for _ in 0..warmups {
            method(count)?;
        }
    }
    let mut rows: Vec<(&'static str, Report, Vec<Sample>)> = Vec::new();
    for (name, method) in methods {
        let mut durations = Vec::with_capacity(samples);
        for _ in 0..samples {
            let before = proc_counters();
            let started = Instant::now();
            let sum = method(count)?;
            let took = started.elapsed();
            let after = proc_counters();
            durations.push(Sample {
                took,
                voluntary: after.voluntary.saturating_sub(before.voluntary),
                involuntary: after.involuntary.saturating_sub(before.involuntary),
                threads: after.threads,
            });
            black_box(sum);
        }
        rows.push((*name, Report { entries: u64::try_from(count)?, bytes: 0 }, durations));
    }
    rows.sort_by_key(|(_, _, samples)| median(samples));
    let header =
        format!("dispatch {count} no-op calls, workers: {}, samples: {samples}, warmups: {warmups}", workers());
    report_table(&header, &rows);
    Ok(())
}

fn direct_noop(count: usize) -> BenchResult<u64> {
    let mut sum = 0_u64;
    for index in 0..count {
        sum = sum.wrapping_add(black_box(index as u64));
    }
    Ok(sum)
}

fn tokio_noop_serial(count: usize) -> BenchResult<u64> {
    runtime().block_on(async {
        let mut sum = 0_u64;
        for index in 0..count {
            sum = sum.wrapping_add(tokio::task::spawn_blocking(move || black_box(index as u64)).await?);
        }
        Ok(sum)
    })
}

fn tokio_noop_wide(count: usize) -> BenchResult<u64> {
    runtime().block_on(async {
        let gate = Arc::new(Semaphore::new(workers()));
        let mut tasks = Vec::with_capacity(count);
        for index in 0..count {
            let permit = Arc::clone(&gate).acquire_owned().await?;
            tasks.push(tokio::spawn(async move {
                let value = tokio::task::spawn_blocking(move || black_box(index as u64))
                    .await
                    .map_err(|error| io::Error::other(error.to_string()))?;
                drop(permit);
                Ok::<_, io::Error>(value)
            }));
        }
        let mut sum = 0_u64;
        for task in tasks {
            sum = sum.wrapping_add(task.await??);
        }
        Ok(sum)
    })
}

/// Keep the unused import surface honest.
fn main() -> BenchResult<()> {
    let mut arguments = std::env::args().skip(1);
    let mode = arguments.next().ok_or_else(|| io::Error::other("usage: <listing|decode|dispatch> ..."))?;
    match mode.as_str() {
        "listing" => {
            let root = PathBuf::from(arguments.next().ok_or_else(|| io::Error::other("missing root"))?);
            let entries = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(20_000);
            let metadata = arguments.next().is_none_or(|value| value == "on");
            let samples = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(9);
            let warmups = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(3);
            listing(&root, entries, metadata, samples, warmups)
        }
        "decode" => {
            let dir = PathBuf::from(arguments.next().ok_or_else(|| io::Error::other("missing image dir"))?);
            let count = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(4);
            let width = arguments.next().map(|value| value.parse::<u32>()).transpose()?.unwrap_or(4000);
            let height = arguments.next().map(|value| value.parse::<u32>()).transpose()?.unwrap_or(3000);
            let samples = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(7);
            let warmups = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(2);
            let paths = generate_images(&dir, count, width, height)?;
            let methods: Vec<(&'static str, fn(&[PathBuf]) -> BenchResult<u64>)> =
                vec![("serial", decode), ("rayon", decode_rayon), ("tokio spawn_blocking", decode_tokio)];
            run_decode(&methods, &paths, samples, warmups)
        }
        "dispatch" => {
            let count = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(20_000);
            let samples = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(7);
            let warmups = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(2);
            let methods: Vec<(&'static str, fn(usize) -> BenchResult<u64>)> = vec![
                ("direct call", direct_noop),
                ("spawn_blocking serial", tokio_noop_serial),
                ("spawn_blocking saturating", tokio_noop_wide),
            ];
            dispatch_bench(count, &methods, samples, warmups)
        }
        other => Err(io::Error::other(format!("unknown mode {other}")).into()),
    }
}

/// Keep the unused import surface honest.
fn _unused(_: &OsStr) {
    let _ = OsStrExt::as_bytes(OsStr::new("x"));
}
