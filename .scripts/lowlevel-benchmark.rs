//! Compare the `std` wrappers we kept with their `rustix` counterparts.
//!
//! Run in release with the harness feature:
//!
//! ```sh
//! cargo run --release --example lowlevel-benchmark --features lowlevel-benchmark
//! ```
//!
//! Every case reports the median nanoseconds per operation over [`ROUNDS`]
//! rounds. The clocks are the interesting ones: both sides reach
//! `clock_gettime`, and whether that goes through the vDSO decides the result.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use rustix::time::{ClockId, clock_gettime};
use std::hint::black_box;
use std::io::Read;
use std::time::{Instant, SystemTime};

/// Measured rounds per case; the median hides scheduler noise.
const ROUNDS: usize = 9;
/// Calls per round for the clock and process cases.
const ITERATIONS: u32 = 2_000_000;
/// Calls per round for the file cases, which are syscall-bound.
const IO_ITERATIONS: u32 = 20_000;

fn median(samples: &mut [u128]) -> u128 {
    samples.sort_unstable();
    samples.get(samples.len() / 2).copied().unwrap_or(0)
}

fn measure(iterations: u32, mut op: impl FnMut() -> u64) -> u128 {
    let mut samples = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let start = Instant::now();
        let mut sink = 0u64;
        for _ in 0..iterations {
            sink = sink.wrapping_add(op());
        }
        black_box(sink);
        samples.push(start.elapsed().as_nanos() / u128::from(iterations));
    }
    median(&mut samples)
}

fn clocks() -> Vec<(&'static str, u128)> {
    // Both sides only read the clock and black-box the result, so the case
    // measures the clock call itself and no arithmetic around it.
    let instant = measure(ITERATIONS, || {
        black_box(Instant::now());
        0
    });
    let monotonic = measure(ITERATIONS, || {
        black_box(clock_gettime(ClockId::Monotonic));
        0
    });
    let system = measure(ITERATIONS, || {
        black_box(SystemTime::now());
        0
    });
    let realtime = measure(ITERATIONS, || {
        black_box(clock_gettime(ClockId::Realtime));
        0
    });
    vec![
        ("std Instant::now", instant),
        ("rustix monotonic", monotonic),
        ("std SystemTime::now", system),
        ("rustix realtime", realtime),
    ]
}

fn process_id() -> Vec<(&'static str, u128)> {
    let std_id = measure(ITERATIONS, || u64::from(std::process::id()));
    let rustix_id = measure(ITERATIONS, || u64::from(rustix::process::getpid().as_raw_pid().cast_unsigned()));
    vec![("std process::id", std_id), ("rustix getpid", rustix_id)]
}

fn file_io(path: &std::path::Path) -> Vec<(&'static str, u128)> {
    let std_read = measure(IO_ITERATIONS, || {
        let mut buffer = [0u8; 4096];
        std::fs::File::open(path)
            .and_then(|mut file| file.read(&mut buffer))
            .map_or(0, |count| u64::try_from(count).unwrap_or(0))
    });
    let rustix_read = measure(IO_ITERATIONS, || {
        let mut buffer = [0u8; 4096];
        let Ok(fd) = tfm::sys::file::open_read(path) else {
            return 0;
        };
        rustix::io::read(&fd, &mut buffer).map_or(0, |count| u64::try_from(count).unwrap_or(0))
    });
    vec![("std File open+read", std_read), ("rustix open+read", rustix_read)]
}

fn main() -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!("tfm-lowlevel-benchmark-{}", std::process::id()));
    std::fs::write(&path, [7u8; 4096])?;

    let mut cases = clocks();
    cases.extend(process_id());
    cases.extend(file_io(&path));

    println!("{:<24} {:>8}", "case", "ns/op");
    for (name, nanos) in cases {
        println!("{name:<24} {nanos:>8}");
    }

    let _ = std::fs::remove_file(&path);
    Ok(())
}
