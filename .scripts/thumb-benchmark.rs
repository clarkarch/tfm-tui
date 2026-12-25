//! Throwaway diagnostic: time thumbnail decode alone and with parallel workers.
//!
//! `cargo run --release --example thumb-benchmark -- /path/to/photo.jpg`

#![allow(clippy::print_stdout, reason = "throwaway benchmark harness output")]
#![allow(clippy::expect_used, reason = "throwaway benchmark harness output")]

use std::time::Instant;
use tfm::thumbs::{ThumbnailBox, decode};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: thumb-benchmark <image> [runs]")?;
    let runs: usize = std::env::args().nth(2).map_or(Ok(10), |value| value.parse())?;
    let workers: usize = std::env::args().nth(3).map_or(Ok(2), |value| value.parse())?;
    let bytes = std::fs::read(&path)?;
    let box_pixels = ThumbnailBox::clamped(144, 48);

    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let started = Instant::now();
        let pixels = decode::decode(&bytes, box_pixels).map_err(decode::DecodeError::reason)?;
        times.push(started.elapsed());
        std::hint::black_box(pixels);
    }
    times.sort();
    let median = times.get(times.len() / 2).copied().unwrap_or_default();
    println!("source {} KiB, box {}x{}", bytes.len() / 1024, box_pixels.width(), box_pixels.height());
    println!("single decode median {median:?}, min {:?}, max {:?}", times.first(), times.last());

    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let bytes = &bytes;
            scope.spawn(move || {
                for _ in 0..runs {
                    std::hint::black_box(decode::decode(bytes, box_pixels).expect("the fixture decodes"));
                }
            });
        }
    });
    println!("{workers} workers, {runs} each: {:?} total", started.elapsed());
    Ok(())
}
