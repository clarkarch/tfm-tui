//! Capped recursive-search benchmark.
//!
//! Compares the walk lanes a search can use:
//!
//! - `std::fs::read_dir` plus `DirEntry::file_type`
//! - `rustix::fs::RawDir` plus `openat` and `statat`
//! - external `fd` plus a follow-up stat of each match
//!
//! Every lane uses the same case-insensitive substring rule, hidden filter, and
//! 200-match cap. Each run stops as soon as the cap is reached.

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, RawDir, openat, statat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: usize = 200;
const BUFFER_SIZE: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Std,
    Rustix,
    Fd,
}

impl Method {
    const fn label(self) -> &'static str {
        match self {
            Self::Std => "std::fs::read_dir",
            Self::Rustix => "rustix RawDir",
            Self::Fd => "external fd",
        }
    }
}

/// One measured run.
#[derive(Debug, Clone, Copy)]
struct Run {
    elapsed: Duration,
    visited: usize,
    matches: usize,
}

fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.iter().zip(needle).all(|(left, right)| left.eq_ignore_ascii_case(right)))
}

fn hidden(name: &[u8]) -> bool {
    name.first() == Some(&b'.')
}

fn std_search(root: &Path, query: &[u8]) -> io::Result<Run> {
    let start = Instant::now();
    let mut visited = 0usize;
    let mut matches = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        if matches >= LIMIT {
            break;
        }
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let bytes = name.as_bytes();
            if hidden(bytes) {
                continue;
            }
            visited += 1;
            let kind = entry.file_type()?;
            if contains_ci(bytes, query) {
                matches += 1;
                if matches >= LIMIT {
                    break;
                }
            }
            if kind.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(Run { elapsed: start.elapsed(), visited, matches })
}

fn rustix_search(root: &Path, query: &[u8]) -> io::Result<Run> {
    let start = Instant::now();
    let mut visited = 0usize;
    let mut matches = 0usize;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let root_fd = openat(CWD, root, flags, Mode::empty())?;
    let mut stack = vec![root_fd];
    let mut buffer = Vec::<u8>::with_capacity(BUFFER_SIZE);
    'directories: while let Some(directory) = stack.pop() {
        if matches >= LIMIT {
            break;
        }
        loop {
            let mut retry = false;
            {
                let mut iterator = RawDir::new(&directory, buffer.spare_capacity_mut());
                while let Some(entry) = iterator.next() {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(Errno::INVAL) => {
                            retry = true;
                            break;
                        }
                        Err(error) => return Err(error.into()),
                    };
                    let name = entry.file_name().to_bytes();
                    if name == b"." || name == b".." || hidden(name) {
                        continue;
                    }
                    visited += 1;
                    let is_directory = matches!(entry.file_type(), FileType::Directory);
                    if contains_ci(name, query) {
                        matches += 1;
                        // Stat the match, as building an Entry does.
                        let _ = statat(&directory, Path::new(OsStr::from_bytes(name)), AtFlags::SYMLINK_NOFOLLOW);
                        if matches >= LIMIT {
                            continue 'directories;
                        }
                    }
                    if is_directory {
                        let child = openat(&directory, Path::new(OsStr::from_bytes(name)), flags, Mode::empty())?;
                        stack.push(child);
                    }
                }
            }
            if !retry {
                break;
            }
            let next = buffer.capacity().saturating_mul(2).max(BUFFER_SIZE);
            buffer.reserve(next);
        }
    }
    Ok(Run { elapsed: start.elapsed(), visited, matches })
}

fn fd_search(root: &Path, query: &[u8]) -> io::Result<Run> {
    let start = Instant::now();
    let query = String::from_utf8_lossy(query);
    let output = Command::new("fd")
        .args([
            "--color",
            "never",
            "--fixed-strings",
            "--ignore-case",
            "--absolute-path",
            "--max-results",
            &LIMIT.to_string(),
            "--",
            &query,
        ])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let mut matches = 0usize;
    for line in output.stdout.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        matches += 1;
        // fd returns paths, so the caller still stats each match.
        let _ = fs::symlink_metadata(OsStr::from_bytes(line));
    }
    Ok(Run { elapsed: start.elapsed(), visited: 0, matches })
}

fn measure(method: Method, root: &Path, query: &[u8]) -> io::Result<Run> {
    match method {
        Method::Std => std_search(root, query),
        Method::Rustix => rustix_search(root, query),
        Method::Fd => fd_search(root, query),
    }
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    samples.get(samples.len() / 2).copied().unwrap_or_default()
}

fn bench(label: &str, root: &Path, query: &str, samples: usize, warmups: usize) -> io::Result<()> {
    println!("\n{label}: query {query:?}, cap {LIMIT}");
    let mut baseline = None;
    for method in [Method::Std, Method::Rustix, Method::Fd] {
        for _ in 0..warmups {
            let _ = measure(method, root, query.as_bytes())?;
        }
        let mut times = Vec::with_capacity(samples);
        let mut visited = 0usize;
        let mut matches = 0usize;
        for _ in 0..samples {
            let run = measure(method, root, query.as_bytes())?;
            times.push(run.elapsed);
            visited = run.visited;
            matches = run.matches;
        }
        let median = median(times);
        if baseline.is_none() {
            baseline = Some(median);
        }
        let relative = baseline
            .filter(|base| !base.is_zero())
            .map(|base| median.as_secs_f64() * 100.0 / base.as_secs_f64())
            .unwrap_or(100.0);
        println!(
            "  {:<20} median {:>9.3} ms  rel {:>5.0}%  visited {:>7}  matches {:>3}",
            method.label(),
            median.as_secs_f64() * 1000.0,
            relative,
            visited,
            matches
        );
    }
    Ok(())
}

fn verify(root: &Path, query: &str) -> io::Result<()> {
    let expected = measure(Method::Std, root, query.as_bytes())?.matches;
    for method in [Method::Rustix, Method::Fd] {
        let got = measure(method, root, query.as_bytes())?.matches;
        assert_eq!(got, expected, "{} disagrees for {query:?}", method.label());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args_os().nth(1).map(PathBuf::from).ok_or("usage: <generated root>")?;
    println!("tmpfs/ext4 plus cpu count change the result; warm cache only");

    for query in ["needle", "rare", "nomatch"] {
        verify(&root.join("small"), query)?;
        verify(&root.join("balanced"), query)?;
        verify(&root.join("deep"), query)?;
    }

    bench("small, 100 files", &root.join("small"), "needle", 21, 3)?;
    bench("balanced, 16.6k files", &root.join("balanced"), "needle", 9, 2)?;
    bench("balanced, 16.6k files", &root.join("balanced"), "rare", 9, 2)?;
    bench("balanced, 16.6k files", &root.join("balanced"), "nomatch", 9, 2)?;
    bench("deep, 2.3k files", &root.join("deep"), "needle", 9, 2)?;
    bench("deep, 2.3k files", &root.join("deep"), "rare", 9, 2)?;
    bench("deep, 2.3k files", &root.join("deep"), "nomatch", 9, 2)?;
    Ok(())
}
