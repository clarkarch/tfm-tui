//! Measure the non-recursive filter rebuild over synthetic entry names.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use std::time::{Duration, Instant};
use tfm::fs::search::{Rank, compare_ranks, match_name};

const SAMPLES: usize = 21;

fn main() {
    for count in [1_000_usize, 20_000, 100_000] {
        let names: Vec<String> = (0..count).map(|index| format!("file-{index:06}-report.txt")).collect();
        for query in ["rep", "file-00001", "zzq"] {
            let samples = measure(&names, query);
            println!("{count} entries, query {query:?}: median {}", display(median(&samples)));
        }
    }
}

fn measure(names: &[String], query: &str) -> Vec<Duration> {
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        let mut ranked: Vec<(usize, Rank)> = names
            .iter()
            .enumerate()
            .filter_map(|(index, name)| match_name(name, query).map(|rank| (index, rank)))
            .collect();
        ranked.sort_by(|(_, left), (_, right)| compare_ranks(left, right));
        std::hint::black_box(&ranked);
        samples.push(started.elapsed());
    }
    samples
}

fn median(samples: &[Duration]) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied().unwrap_or_default()
}

fn display(value: Duration) -> String {
    format!("{:.3} ms", value.as_secs_f64() * 1_000.0)
}
