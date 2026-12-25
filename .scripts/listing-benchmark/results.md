# Listing benchmark results

Measured on 2026-11-18 with:

- Rust 1.99.1
- `fd` 10.5.0
- `rustix` 1.1.6 using its default Linux raw backend
- 2 logical CPU threads
- ext4 on `/dev/sda2`
- warm filesystem cache
- release builds

Each run materializes and consumes the path for every entry. Metadata modes also read metadata for every entry. Sorting, rendering, and watcher work are excluded.

`rustix::fs::Dir` and `rustix::fs::RawDir` use Linux `getdents64` through Rustix's safe API. `RawDir` avoids allocating an owned name for every entry and requires the caller to own the buffer.

## One ordinary directory

Root: `src`, 9 entries.

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 0.006 ms |
| 2 | `rustix::fs::Dir` | 0.006 ms |
| 3 | `std::fs::read_dir` | 0.008 ms |
| 4 | `scandir::Walk` | 0.221 ms |
| 5 | external `fd` | 15.511 ms |

External `fd` remains about 2,800 times slower for a tiny folder because process startup dominates.

## One large directory

Root: generated `wide` directory, 100,000 entries.

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 40.947 ms |
| 2 | `rustix::fs::Dir` | 47.161 ms |
| 3 | `std::fs::read_dir` | 50.008 ms |
| 4 | `scandir::Walk` | 173.396 ms |
| 5 | external `fd` | 201.598 ms |

With metadata for every entry:

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 166.953 ms |
| 2 | `rustix::fs::Dir` | 176.374 ms |
| 3 | `std::fs::read_dir` | 180.358 ms |
| 4 | `scandir::Scandir` | 288.587 ms |
| 5 | external `fd` plus `stat` | 316.944 ms |

## Balanced recursive tree

Root: generated `balanced` directory, 71,808 entries.

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 40.102 ms |
| 2 | `std::fs::read_dir` | 47.264 ms |
| 3 | `ignore` parallel | 47.642 ms |
| 4 | `rustix::fs::Dir` | 48.929 ms |
| 5 | `walkdir` | 50.599 ms |
| 6 | `ignore` sequential | 56.271 ms |
| 7 | `jwalk` Rayon | 63.437 ms |
| 8 | `jwalk` serial | 67.750 ms |
| 9 | `scandir::Walk` | 110.807 ms |
| 10 | external `fd` | 120.534 ms |

With metadata for every entry:

| Rank | Method | Median |
|---|---|---:|
| 1 | `ignore` parallel | 130.451 ms |
| 2 | `rustix::fs::RawDir` | 140.024 ms |
| 3 | `rustix::fs::Dir` | 152.697 ms |
| 4 | `std::fs::read_dir` | 153.431 ms |
| 5 | `walkdir` | 168.074 ms |
| 6 | `ignore` sequential | 179.892 ms |
| 7 | `jwalk` Rayon | 191.073 ms |
| 8 | `jwalk` serial | 202.593 ms |
| 9 | `scandir::Scandir` | 204.030 ms |
| 10 | external `fd` plus `stat` | 224.905 ms |

## Deep recursive tree

Root: generated `deep` directory, 512 nested levels and 8,704 entries.

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 15.413 ms |
| 2 | `std::fs::read_dir` | 16.481 ms |
| 3 | `rustix::fs::Dir` | 19.362 ms |
| 4 | `jwalk` serial | 23.188 ms |
| 5 | `walkdir` | 23.321 ms |
| 6 | `ignore` sequential | 28.113 ms |
| 7 | `ignore` parallel | 34.006 ms |
| 8 | `jwalk` Rayon | 37.248 ms |
| 9 | `scandir::Walk` | 62.552 ms |
| 10 | external `fd` | 104.440 ms |

## Real recursive tree

Root: `/usr`, 542,251 entries.

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 499.614 ms |
| 2 | `std::fs::read_dir` | 595.111 ms |
| 3 | `walkdir` | 615.998 ms |
| 4 | `ignore` parallel | 635.258 ms |
| 5 | `rustix::fs::Dir` | 647.021 ms |
| 6 | `ignore` sequential | 686.549 ms |
| 7 | `jwalk` Rayon | 827.782 ms |
| 8 | `jwalk` serial | 828.722 ms |
| 9 | external `fd` | 1,165.488 ms |
| 10 | `scandir::Walk` | 1,396.450 ms |

With metadata for every entry:

| Rank | Method | Median |
|---|---|---:|
| 1 | `rustix::fs::RawDir` | 1,192.821 ms |
| 2 | `ignore` parallel | 1,198.885 ms |
| 3 | `rustix::fs::Dir` | 1,378.020 ms |
| 4 | `std::fs::read_dir` | 1,387.929 ms |
| 5 | `walkdir` | 1,566.731 ms |
| 6 | `ignore` sequential | 1,707.936 ms |
| 7 | external `fd` plus `stat` | 1,742.029 ms |
| 8 | `jwalk` Rayon | 1,771.888 ms |
| 9 | `scandir::Scandir` | 1,815.656 ms |
| 10 | `jwalk` serial | 1,872.247 ms |

## Result

- `rustix::fs::RawDir` is the fastest pure Rust option for current-folder listing and path-only recursive walking.
- `std::fs::read_dir` remains close enough to be the simplest robust choice when a 10 to 20 percent difference does not justify low-level buffer handling.
- `ignore` parallel is the strongest metadata-heavy recursive option on the synthetic tree and ties `RawDir` on `/usr`.
- External `fd` loses on full-tree enumeration because process startup and path serialization dominate.
- `fd` may still be useful for a filtered search that stops after a small number of early matches. That case is not a full-tree listing benchmark and needs a separate benchmark.

## Buffer size, 2026-11-18

`RawDir` takes a caller-owned buffer. The question was whether a larger one pays for itself by cutting `getdents64` calls. It does not.

Temporary variants named `RawDir 8K`, `32K`, `64K`, `256K`, and `1M` were added to the runner and measured on the generated `wide` directory. Three runs, medians in milliseconds:

| Buffer | Run 1 | Run 2 | Run 3 |
|---|---:|---:|---:|
| 8 KiB | 48.428 | 45.804 | 43.796 |
| 32 KiB | 44.007 | 43.330 | 43.064 |
| 64 KiB | 43.769 | 43.569 | 43.523 |
| 256 KiB | 44.586 | 43.416 | 43.394 |
| 1 MiB | 44.441 | 43.384 | 43.830 |

The same holds with metadata: `32K`, `256K`, and `1M` landed at 172.1, 170.0, and 169.5 ms on `wide`, inside the noise of a `statx`-dominated run. Recursive `balanced` put `32K` first at 39.3 ms against 39.7 and 39.9 ms.

Two things confirm this is the floor rather than a tuning miss:

- A 100,000-entry directory needs about 125 `getdents64` calls at 32 KiB. Even at a generous 1.5 microseconds per call that is 0.2 ms of a 43 ms run, so the ceiling for buffer tuning was never more than half a percent.
- The gap that does exist, about 13 percent to `fs::Dir` and 20 percent to `std::fs::read_dir`, is the per-entry owned name that `RawDir` avoids, not the syscall count.

The benchmark keeps the 32 KiB buffer.

## Streamed pages, cold cache (2026-12-11)

Measured with `.scripts/listing-timing.rs` (Cargo example `listing-timing`) on
`/usr/bin`, 3,811 entries, 536 symlinks. Protocol: `sync; echo 3 > /proc/sys/vm/drop_caches`
before every sample, a `noop` lane first so no lane pays for its own binary, one
sample per process, release build, medians of three.

| Lane | First painted page | Whole directory |
|---|---:|---:|
| `full` (today's path: names, every symlink, sort) | 1,733 ms | 1,733 ms |
| `stream` (512-name pages, symlinks deferred) | **59 ms** | 145 ms |
| `lazy` (names only, no symlinks) | 166 ms | 166 ms |

`/usr/share`, 193,123 entries, first hit against a full walk always-matching
query:

| Lane | First hit | Whole walk |
|---|---:|---:|
| `walk` (settle at the end) | ~25,000 ms | ~25,000 ms |
| `walk-stream` (mark the first hit) | **~1,530 ms** | ~23,800 ms |

What the numbers say:

- The read is not the cost. Names are 166 ms; the symlink phase is ~1,570 ms, and
  the window stat pass already produces the same target answer.
- A page is 29x to first paint and a streamed hit is 17x. Whole-directory totals
  barely move, so streaming is a latency change, never a throughput one.
- Cold-launch timings swing 2x to 4x run to run on the same directory. One sample
  is not a result; `.scripts/listing-timing.rs` and the pty probes need
  `drop_caches` before every sample.
- Warm numbers are useless here: the same read is 3 ms warm.
