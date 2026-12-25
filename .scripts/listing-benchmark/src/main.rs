#![forbid(unsafe_code)]

use std::env;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use ignore::WalkState;
use jwalk::Parallelism;
use walkdir::WalkDir;

type AnyError = Box<dyn Error + Send + Sync>;
type BenchResult<T> = Result<T, AnyError>;

#[derive(Clone, Copy)]
enum Mode {
    Direct,
    DirectMetadata,
    Tree,
    TreeMetadata,
}

impl Mode {
    fn parse(value: &str) -> BenchResult<Self> {
        match value {
            "direct" => Ok(Self::Direct),
            "direct-metadata" => Ok(Self::DirectMetadata),
            "tree" => Ok(Self::Tree),
            "tree-metadata" => Ok(Self::TreeMetadata),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unknown mode {value:?}; expected direct, direct-metadata, tree, or tree-metadata"),
            )
            .into()),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::DirectMetadata => "direct metadata",
            Self::Tree => "tree",
            Self::TreeMetadata => "tree metadata",
        }
    }

    fn metadata(self) -> bool {
        matches!(self, Self::DirectMetadata | Self::TreeMetadata)
    }

    fn direct(self) -> bool {
        matches!(self, Self::Direct | Self::DirectMetadata)
    }
}

#[derive(Clone, Copy, Debug)]
struct Method {
    name: &'static str,
    run: fn(&Path, Mode) -> BenchResult<Outcome>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Outcome {
    entries: usize,
    errors: usize,
    bytes: u64,
    path_bytes: u64,
}

fn path_byte_len(path: &Path) -> u64 {
    u64::try_from(path.as_os_str().as_bytes().len()).unwrap_or(u64::MAX)
}

fn consume_path(path: &Path, outcome: &mut Outcome) {
    outcome.path_bytes = outcome.path_bytes.saturating_add(path_byte_len(path));
}

#[derive(Debug)]
struct Summary {
    method: Method,
    outcome: Outcome,
    samples: Vec<Duration>,
}

fn methods_for(mode: Mode) -> Vec<Method> {
    match mode {
        Mode::Direct => vec![
            Method { name: "std::fs::read_dir", run: run_std },
            Method { name: "rustix::fs::Dir", run: run_rustix_dir },
            Method { name: "rustix::fs::RawDir", run: run_rustix_raw_dir },
            Method { name: "scandir::Walk", run: run_scandir_walk },
            Method { name: "fd", run: run_fd },
        ],
        Mode::DirectMetadata => vec![
            Method { name: "std::fs::read_dir", run: run_std },
            Method { name: "rustix::fs::Dir", run: run_rustix_dir },
            Method { name: "rustix::fs::RawDir", run: run_rustix_raw_dir },
            Method { name: "scandir::Scandir", run: run_scandir_metadata },
            Method { name: "fd + stat", run: run_fd },
        ],
        Mode::Tree => vec![
            Method { name: "std::fs::read_dir", run: run_std },
            Method { name: "rustix::fs::Dir", run: run_rustix_dir },
            Method { name: "rustix::fs::RawDir", run: run_rustix_raw_dir },
            Method { name: "walkdir", run: run_walkdir },
            Method { name: "ignore sequential", run: run_ignore_sequential },
            Method { name: "ignore parallel", run: run_ignore_parallel },
            Method { name: "jwalk serial", run: run_jwalk_serial },
            Method { name: "jwalk rayon", run: run_jwalk_rayon },
            Method { name: "scandir::Walk", run: run_scandir_walk },
            Method { name: "fd", run: run_fd },
        ],
        Mode::TreeMetadata => vec![
            Method { name: "std::fs::read_dir", run: run_std },
            Method { name: "rustix::fs::Dir", run: run_rustix_dir },
            Method { name: "rustix::fs::RawDir", run: run_rustix_raw_dir },
            Method { name: "walkdir", run: run_walkdir },
            Method { name: "ignore sequential", run: run_ignore_sequential },
            Method { name: "ignore parallel", run: run_ignore_parallel },
            Method { name: "jwalk serial", run: run_jwalk_serial },
            Method { name: "jwalk rayon", run: run_jwalk_rayon },
            Method { name: "scandir::Scandir", run: run_scandir_metadata },
            Method { name: "fd + stat", run: run_fd },
        ],
    }
}

fn run_std(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let mut outcome = Outcome::default();

    if mode.direct() {
        let entries = fs::read_dir(root)?;
        for result in entries {
            match result {
                Ok(entry) => {
                    outcome.entries += 1;
                    consume_path(&entry.path(), &mut outcome);
                    if mode.metadata() {
                        match entry.metadata() {
                            Ok(metadata) => outcome.bytes = outcome.bytes.saturating_add(metadata.len()),
                            Err(_) => outcome.errors += 1,
                        }
                    } else if entry.file_type().is_err() {
                        outcome.errors += 1;
                    }
                }
                Err(_) => outcome.errors += 1,
            }
        }
        return Ok(outcome);
    }

    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => {
                outcome.errors += 1;
                continue;
            }
        };

        for result in entries {
            match result {
                Ok(entry) => {
                    outcome.entries += 1;
                    let path = entry.path();
                    consume_path(&path, &mut outcome);
                    let is_directory = if mode.metadata() {
                        match entry.metadata() {
                            Ok(metadata) => {
                                outcome.bytes = outcome.bytes.saturating_add(metadata.len());
                                metadata.is_dir()
                            }
                            Err(_) => {
                                outcome.errors += 1;
                                false
                            }
                        }
                    } else {
                        match entry.file_type() {
                            Ok(file_type) => file_type.is_dir(),
                            Err(_) => {
                                outcome.errors += 1;
                                false
                            }
                        }
                    };

                    if is_directory {
                        pending.push(path);
                    }
                }
                Err(_) => outcome.errors += 1,
            }
        }
    }

    Ok(outcome)
}

fn rustix_open_dir(path: &Path) -> rustix::io::Result<(rustix::fd::OwnedFd, rustix::fs::Dir)> {
    let fd = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?;
    let directory = rustix::fs::Dir::read_from(&fd)?;
    Ok((fd, directory))
}

fn rustix_open_dir_fd(path: &Path) -> rustix::io::Result<rustix::fd::OwnedFd> {
    rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
}

fn rustix_is_dot(name: &std::ffi::CStr) -> bool {
    name.to_bytes() == b"." || name.to_bytes() == b".."
}

fn rustix_is_directory<Fd: rustix::fd::AsFd>(
    fd: &Fd,
    name: &std::ffi::CStr,
    path: &Path,
    file_type: rustix::fs::FileType,
    metadata: bool,
    outcome: &mut Outcome,
) -> bool {
    if !metadata && file_type != rustix::fs::FileType::Unknown {
        return file_type.is_dir();
    }

    let mut mask = rustix::fs::StatxFlags::empty();
    if metadata {
        mask |= rustix::fs::StatxFlags::SIZE;
    }
    if file_type == rustix::fs::FileType::Unknown {
        mask |= rustix::fs::StatxFlags::TYPE;
    }

    match rustix::fs::statx(fd, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW, mask) {
        Ok(stat) => {
            if metadata {
                outcome.bytes = outcome.bytes.saturating_add(stat.stx_size);
            }
            if file_type == rustix::fs::FileType::Unknown {
                rustix::fs::FileType::from_raw_mode(u32::from(stat.stx_mode)).is_dir()
            } else {
                file_type.is_dir()
            }
        }
        Err(rustix::io::Errno::NOSYS) => {
            match rustix::fs::statat(rustix::fs::CWD, path, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => {
                    if metadata {
                        outcome.bytes = outcome.bytes.saturating_add(u64::try_from(stat.st_size).unwrap_or(0));
                    }
                    rustix::fs::FileType::from_raw_mode(stat.st_mode).is_dir()
                }
                Err(_) => {
                    outcome.errors += 1;
                    false
                }
            }
        }
        Err(_) => {
            outcome.errors += 1;
            false
        }
    }
}

fn run_rustix_dir(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let mut outcome = Outcome::default();

    if mode.direct() {
        let (fd, directory) = rustix_open_dir(root)?;
        for result in directory {
            let entry = result?;
            let name = entry.file_name();
            if rustix_is_dot(name) {
                continue;
            }
            outcome.entries += 1;
            let path = root.join(OsStr::from_bytes(name.to_bytes()));
            consume_path(&path, &mut outcome);
            let _ = rustix_is_directory(&fd, name, &path, entry.file_type(), mode.metadata(), &mut outcome);
        }
        return Ok(outcome);
    }

    let mut pending = vec![root.to_path_buf()];
    while let Some(directory_path) = pending.pop() {
        let (fd, directory) = match rustix_open_dir(&directory_path) {
            Ok(directory) => directory,
            Err(_) => {
                outcome.errors += 1;
                continue;
            }
        };

        for result in directory {
            let entry = match result {
                Ok(entry) => entry,
                Err(_) => {
                    outcome.errors += 1;
                    continue;
                }
            };
            let name = entry.file_name();
            if rustix_is_dot(name) {
                continue;
            }
            outcome.entries += 1;
            let path = directory_path.join(OsStr::from_bytes(name.to_bytes()));
            consume_path(&path, &mut outcome);
            if rustix_is_directory(&fd, name, &path, entry.file_type(), mode.metadata(), &mut outcome) {
                pending.push(path);
            }
        }
    }

    Ok(outcome)
}

/// Buffer handed to `RawDir`. Anywhere from 32 KiB to 1 MiB measures the same;
/// 8 KiB is slower. See `results.md` for the buffer-size experiment.
const RAW_DIR_BUFFER: usize = 32 * 1024;

fn run_rustix_raw_dir(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    run_rustix_raw_dir_with_buffer(root, mode, RAW_DIR_BUFFER)
}

fn run_rustix_raw_dir_with_buffer(root: &Path, mode: Mode, buffer_size: usize) -> BenchResult<Outcome> {
    let mut outcome = Outcome::default();
    let mut buffer = Vec::<u8>::with_capacity(buffer_size);

    if mode.direct() {
        let fd = rustix_open_dir_fd(root)?;
        let mut retry = true;
        while retry {
            retry = false;
            {
                let mut iterator = rustix::fs::RawDir::new(&fd, buffer.spare_capacity_mut());
                while let Some(result) = iterator.next() {
                    let entry = match result {
                        Ok(entry) => entry,
                        Err(rustix::io::Errno::INVAL) => {
                            retry = true;
                            break;
                        }
                        Err(error) => return Err(error.into()),
                    };
                    let name = entry.file_name();
                    if rustix_is_dot(name) {
                        continue;
                    }
                    outcome.entries += 1;
                    let path = root.join(OsStr::from_bytes(name.to_bytes()));
                    consume_path(&path, &mut outcome);
                    let _ = rustix_is_directory(&fd, name, &path, entry.file_type(), mode.metadata(), &mut outcome);
                }
            }
            if retry {
                buffer.reserve(buffer.capacity().max(8 * 1024));
            }
        }
        return Ok(outcome);
    }

    let mut pending = vec![root.to_path_buf()];
    while let Some(directory_path) = pending.pop() {
        let fd = match rustix_open_dir_fd(&directory_path) {
            Ok(fd) => fd,
            Err(_) => {
                outcome.errors += 1;
                continue;
            }
        };

        let mut retry = true;
        while retry {
            retry = false;
            {
                let mut iterator = rustix::fs::RawDir::new(&fd, buffer.spare_capacity_mut());
                while let Some(result) = iterator.next() {
                    let entry = match result {
                        Ok(entry) => entry,
                        Err(rustix::io::Errno::INVAL) => {
                            retry = true;
                            break;
                        }
                        Err(error) => return Err(error.into()),
                    };
                    let name = entry.file_name();
                    if rustix_is_dot(name) {
                        continue;
                    }
                    outcome.entries += 1;
                    let path = directory_path.join(OsStr::from_bytes(name.to_bytes()));
                    consume_path(&path, &mut outcome);
                    if rustix_is_directory(&fd, name, &path, entry.file_type(), mode.metadata(), &mut outcome) {
                        pending.push(path);
                    }
                }
            }
            if retry {
                buffer.reserve(buffer.capacity().max(8 * 1024));
            }
        }
    }

    Ok(outcome)
}

fn run_walkdir(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let mut outcome = Outcome::default();
    let mut builder = WalkDir::new(root).follow_links(false);
    if mode.direct() {
        builder = builder.max_depth(1);
    }

    for result in builder {
        match result {
            Ok(entry) => {
                if entry.depth() == 0 {
                    continue;
                }
                outcome.entries += 1;
                consume_path(entry.path(), &mut outcome);
                if mode.metadata() {
                    match entry.metadata() {
                        Ok(metadata) => outcome.bytes = outcome.bytes.saturating_add(metadata.len()),
                        Err(_) => outcome.errors += 1,
                    }
                }
            }
            Err(_) => outcome.errors += 1,
        }
    }

    Ok(outcome)
}

fn ignore_builder(root: &Path, mode: Mode) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .parents(false)
        .ignore(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .follow_links(false);
    if mode.direct() {
        builder.max_depth(Some(1));
    }
    builder
}

fn run_ignore_sequential(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let mut outcome = Outcome::default();
    for result in ignore_builder(root, mode).build() {
        match result {
            Ok(entry) => {
                if entry.depth() == 0 {
                    continue;
                }
                outcome.entries += 1;
                consume_path(entry.path(), &mut outcome);
                if mode.metadata() {
                    match entry.metadata() {
                        Ok(metadata) => outcome.bytes = outcome.bytes.saturating_add(metadata.len()),
                        Err(_) => outcome.errors += 1,
                    }
                }
            }
            Err(_) => outcome.errors += 1,
        }
    }
    Ok(outcome)
}

fn run_ignore_parallel(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let entries = AtomicUsize::new(0);
    let errors = AtomicUsize::new(0);
    let bytes = AtomicU64::new(0);
    let path_bytes = AtomicU64::new(0);

    ignore_builder(root, mode).build_parallel().run(|| {
        Box::new(|result: Result<ignore::DirEntry, ignore::Error>| {
            match result {
                Ok(entry) => {
                    if entry.depth() == 0 {
                        return WalkState::Continue;
                    }
                    entries.fetch_add(1, Ordering::Relaxed);
                    path_bytes.fetch_add(path_byte_len(entry.path()), Ordering::Relaxed);
                    if mode.metadata() {
                        match entry.metadata() {
                            Ok(metadata) => {
                                bytes.fetch_add(metadata.len(), Ordering::Relaxed);
                            }
                            Err(_) => {
                                errors.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
                Err(_) => {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
            }
            WalkState::Continue
        })
    });

    Ok(Outcome {
        entries: entries.load(Ordering::Relaxed),
        errors: errors.load(Ordering::Relaxed),
        bytes: bytes.load(Ordering::Relaxed),
        path_bytes: path_bytes.load(Ordering::Relaxed),
    })
}

fn run_jwalk_serial(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    run_jwalk_with_parallelism(root, mode, Parallelism::Serial)
}

fn run_jwalk_rayon(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    run_jwalk_with_parallelism(root, mode, Parallelism::RayonDefaultPool { busy_timeout: Duration::from_secs(1) })
}

fn run_jwalk_with_parallelism(root: &Path, mode: Mode, parallelism: Parallelism) -> BenchResult<Outcome> {
    let mut outcome = Outcome::default();
    let mut builder = jwalk::WalkDir::new(root).skip_hidden(false).follow_links(false).parallelism(parallelism);
    if mode.direct() {
        builder = builder.max_depth(1);
    }

    for result in builder {
        match result {
            Ok(entry) => {
                if entry.depth() == 0 {
                    continue;
                }
                outcome.entries += 1;
                consume_path(&entry.path(), &mut outcome);
                if mode.metadata() {
                    match entry.metadata() {
                        Ok(metadata) => outcome.bytes = outcome.bytes.saturating_add(metadata.len()),
                        Err(_) => outcome.errors += 1,
                    }
                }
            }
            Err(_) => outcome.errors += 1,
        }
    }
    Ok(outcome)
}

fn run_scandir_walk(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let max_depth = if mode.direct() { 1 } else { usize::MAX };
    let mut walker = scandir::Walk::new(root, None)?.skip_hidden(false).follow_links(false).max_depth(max_depth);
    let toc = walker.collect()?;
    let path_bytes = toc
        .files
        .iter()
        .chain(&toc.dirs)
        .chain(&toc.symlinks)
        .chain(&toc.other)
        .map(|path| path_byte_len(Path::new(path)))
        .fold(0_u64, u64::saturating_add);
    Ok(Outcome {
        entries: toc.files.len() + toc.dirs.len() + toc.symlinks.len() + toc.other.len(),
        errors: toc.errors.len(),
        bytes: 0,
        path_bytes,
    })
}

fn run_scandir_metadata(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let max_depth = if mode.direct() { 1 } else { usize::MAX };
    let mut scanner = scandir::Scandir::new(root, None)?.skip_hidden(false).follow_links(false).max_depth(max_depth);
    let results = scanner.collect()?;
    let bytes = results.results.iter().map(scandir::ScandirResult::size).fold(0_u64, u64::saturating_add);
    let path_bytes =
        results.results.iter().map(|entry| path_byte_len(Path::new(entry.path()))).fold(0_u64, u64::saturating_add);
    Ok(Outcome { entries: results.results.len().saturating_sub(1), errors: results.errors.len(), bytes, path_bytes })
}

fn run_fd(root: &Path, mode: Mode) -> BenchResult<Outcome> {
    let mut command = Command::new("fd");
    command
        .arg("--unrestricted")
        .arg("--no-follow")
        .arg("--print0")
        .arg("--type")
        .arg("f")
        .arg("--type")
        .arg("d")
        .arg("--type")
        .arg("l")
        .arg("--type")
        .arg("s")
        .arg("--type")
        .arg("p")
        .arg("--type")
        .arg("b")
        .arg("--type")
        .arg("c");
    if mode.direct() {
        command.arg("--max-depth").arg("1");
    }
    command.arg("^").arg(root).stdout(Stdio::piped()).stderr(Stdio::null());

    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("fd stdout was not piped"))?;
    let mut reader = io::BufReader::new(stdout);
    let mut buffer = [0_u8; 64 * 1024];
    let mut pending = Vec::<u8>::new();
    let mut outcome = Outcome::default();

    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }

        for byte in &buffer[..read] {
            if *byte != 0 {
                pending.push(*byte);
                continue;
            }

            outcome.entries += 1;
            let bytes = std::mem::take(&mut pending);
            let path = PathBuf::from(OsString::from_vec(bytes));
            consume_path(&path, &mut outcome);
            if mode.metadata() {
                match fs::symlink_metadata(&path) {
                    Ok(metadata) => outcome.bytes = outcome.bytes.saturating_add(metadata.len()),
                    Err(_) => outcome.errors += 1,
                }
            }
        }
    }

    if !pending.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "fd ended with an unterminated path").into());
    }

    let status = child.wait()?;
    if !status.success() {
        outcome.errors += 1;
    }
    Ok(outcome)
}

fn median(samples: &[Duration]) -> Duration {
    let mut values = samples.to_vec();
    values.sort_unstable();
    values[values.len() / 2]
}

fn format_duration(duration: Duration) -> String {
    format!("{:.3} ms", duration.as_secs_f64() * 1000.0)
}

fn run_benchmark(root: &Path, mode: Mode, samples: usize, warmups: usize) -> BenchResult<()> {
    let methods = methods_for(mode);

    for method in &methods {
        for _ in 0..warmups {
            (method.run)(root, mode)?;
        }
    }

    let mut results = Vec::<Summary>::new();
    for method in methods {
        let mut durations = Vec::with_capacity(samples);
        let mut expected = None::<Outcome>;
        for _ in 0..samples {
            let started = Instant::now();
            let outcome = (method.run)(root, mode)?;
            durations.push(started.elapsed());
            if let Some(expected) = expected {
                if expected.entries != outcome.entries {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "{} returned inconsistent entry counts: {} and {}",
                            method.name, expected.entries, outcome.entries
                        ),
                    )
                    .into());
                }
            } else {
                expected = Some(outcome);
            }
        }
        let outcome = expected.ok_or_else(|| io::Error::other("no benchmark samples ran"))?;
        results.push(Summary { method, outcome, samples: durations });
    }

    results.sort_by_key(|summary| median(&summary.samples));
    let fastest = median(&results[0].samples).as_secs_f64();

    println!("root: {}", root.display());
    println!("mode: {}", mode.name());
    println!("samples: {samples}, warmups: {warmups}");
    println!(
        "{:<2} {:<22} {:>10} {:>7} {:>12} {:>12} {:>12} {:>8}",
        "rank", "method", "entries", "errors", "median", "min", "max", "relative"
    );

    for (index, summary) in results.iter().enumerate() {
        let median = median(&summary.samples);
        let min = summary.samples.iter().min().copied().ok_or_else(|| io::Error::other("missing benchmark samples"))?;
        let max = summary.samples.iter().max().copied().ok_or_else(|| io::Error::other("missing benchmark samples"))?;
        let relative = median.as_secs_f64() / fastest;
        println!(
            "{:<2} {:<22} {:>10} {:>7} {:>12} {:>12} {:>12} {:>7.2}x",
            index + 1,
            summary.method.name,
            summary.outcome.entries,
            summary.outcome.errors,
            format_duration(median),
            format_duration(min),
            format_duration(max),
            relative,
        );
    }

    Ok(())
}

fn main() -> BenchResult<()> {
    let mut arguments = env::args().skip(1);
    let mode = Mode::parse(&arguments.next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "usage: tfm-listing-benchmark <mode> <root> [samples] [warmups]")
    })?)?;
    let root = PathBuf::from(arguments.next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "usage: tfm-listing-benchmark <mode> <root> [samples] [warmups]")
    })?);
    let samples = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(7);
    let warmups = arguments.next().map(|value| value.parse::<usize>()).transpose()?.unwrap_or(2);

    if samples == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "samples must be greater than zero").into());
    }

    run_benchmark(&root, mode, samples, warmups)
}
