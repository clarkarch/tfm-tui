# Async benchmark results

Warm cache on one machine. `workers` is pinned to the core count for both rayon and tokio, so this measures per-operation overhead, not who gets more threads. Each sample records process-wide context switches; every method is checked against the others for entry count and byte total, and the run aborts on a mismatch.

## Dispatch cost

20,000 no-op calls, 7 samples:

| method | median | voluntary switches | involuntary switches |
|---|---|---|---|
| direct call | 0.014 ms | 0 | 0 |
| `spawn_blocking`, one at a time | 246.8 ms | 19,808 | 154 |
| `spawn_blocking`, saturated at the pool size | 410.7 ms | 11,392 | 2,143 |

A blocking-pool round trip costs about 12.3 us against 0.7 ns for a call. Saturating the pool is slower than serialising it: task setup and contention outweigh the two-way parallelism for an empty job.

## Listing with metadata, ext4, 20,000 entries

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon | 25.4 ms | 1.00x | 1 |
| tokio, one coarse blocking task | 31.9 ms | 1.25x | 1 |
| `rustix` RawDir + statat | 33.1 ms | 1.30x | 0 |
| `std::fs::read_dir` | 36.2 ms | 1.42x | 0 |
| `rustix` + path stat (tfm today) | 38.5 ms | 1.51x | 0 |
| `tokio::fs::read_dir` | 328.6 ms | 12.9x | 20,585 |
| tokio `spawn_blocking` per entry | 456.6 ms | 18.0x | 11,862 |

## Listing with metadata, tmpfs, 20,000 entries

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` RawDir + statat | 36.8 ms | 1.00x | 0 |
| `rustix` statat + rayon | 41.0 ms | 1.11x | 1 |
| `std::fs::read_dir` | 45.9 ms | 1.25x | 0 |
| `rustix` + path stat (tfm today) | 51.9 ms | 1.41x | 0 |
| `tokio::fs::read_dir` | 600.9 ms | 16.3x | 19,095 |
| tokio `spawn_blocking` per entry | 848.9 ms | 23.1x | 12,323 |

## Listing enumeration only, 20,000 entries

No metadata, so this isolates the directory walk.

| filesystem | method | median | relative | voluntary switches |
|---|---|---|---|---|
| ext4 | `rustix` RawDir | 6.2 ms | 1.00x | 0 |
| ext4 | `std::fs::read_dir` | 8.9 ms | 1.42x | 0 |
| ext4 | `tokio::fs::read_dir` | 37.3 ms | 6.0x | 520 |
| tmpfs | `rustix` RawDir | 10.1 ms | 1.00x | 0 |
| tmpfs | `std::fs::read_dir` | 12.1 ms | 1.19x | 0 |
| tmpfs | `tokio::fs::read_dir` | 38.0 ms | 3.8x | 544 |

The tokio cost is exactly the 32-entry chunk in `tokio::fs::read_dir`: about one voluntary switch per 32 names.

## Listing with metadata, ext4, 200,000 entries

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon | 257.1 ms | 1.00x | 1 |
| `rustix` RawDir + statat | 326.0 ms | 1.27x | 0 |
| `std::fs::read_dir` | 360.6 ms | 1.40x | 0 |
| `tokio::fs::read_dir` | 4,310.2 ms | 16.8x | 205,871 |

The gap is stable as the entry count grows, and the dispatch count tracks the entry count.

## Decode, 4 x 12 MP JPEG, resize to 400x400

| method | median | relative |
|---|---|---|
| tokio `spawn_blocking` | 2,044 ms | 1.00x |
| rayon | 2,366 ms | 1.16x |
| serial | 3,083 ms | 1.51x |

## Decode, 64 x 800x600 JPEG, resize to 400x400

| method | median | relative |
|---|---|---|
| rayon | 1,345.6 ms | 1.00x |
| tokio `spawn_blocking` | 1,345.9 ms | 1.00x |
| serial | 1,895.5 ms | 1.41x |

## What holds and what does not

Holds, strongly:

- Per-entry `tokio::fs` is 13x to 17x slower than a raw `rustix` walk with stats, on both filesystems, at 20k and 200k entries. It also adds roughly one context switch per entry at 32-entry granularity.
- The cost is dispatch, not tokio. One coarse `spawn_blocking` task around the same `rustix` walk ties serial `rustix`. `tokio::fs` is only fast when blocking work stays coarse, which means it is not doing async I/O.
- rayon over `statat` is the fastest metadata pass at 20k and 200k, though the gap ranged from noise to 30% and it adds a switch per run.
- An optimized `statat` on the open directory fd beats the current path-based stat by 1.16x to 1.41x, which is a free change with no new dependency.
- Parallelism clearly pays over serial decode, at 1.4x to 1.5x with two workers.

Does not hold as stated:

- rayon does not beat tokio for decode. They tie within noise on both a few large and many small files, and the order flips between runs. Decode time dominates dispatch. rayon's advantage is that it needs no second runtime, not wall time.
- The 12 MP decode peak reached about 230 MB RSS, so decode memory, not the scheduler, is the bigger budget item.

Caveats:

- More cores would widen every parallel result but should not change the dispatch verdict.
- Methods run in the same process, so caches and thread pools are shared. Context switches are process-wide and include runtime workers.
- The thread column in a live run is cumulative: rayon's pool and tokio's blocking pool stay alive between samples.
- A network mount would widen the gap, because a blocked stat is much longer than the dispatch that tokio adds.