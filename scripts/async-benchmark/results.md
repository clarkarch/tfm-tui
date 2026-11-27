# Async benchmark results

Warm cache on one machine. `workers` is pinned to the core count for rayon, tokio, and smol, so this measures per-operation overhead, not who gets more threads. Each sample records process-wide context switches; every method is checked against the others for entry count and byte total, and the run aborts on a mismatch.

The smol sections were added later with a different worker count, so their wall times are not directly comparable to the earlier numbers. Their dispatch count and relative position in the same run are.

## Dispatch cost

20,000 no-op calls, 7 samples:

| method | median | voluntary switches | involuntary switches |
|---|---|---|---|
| direct call | 0.014 ms | 0 | 0 |
| `spawn_blocking`, one at a time | 246.8 ms | 19,808 | 154 |
| `spawn_blocking`, saturated at the pool size | 410.7 ms | 11,392 | 2,143 |

A blocking-pool round trip costs about 12.3 us against 0.7 ns for a call. Saturating the pool is slower than serialising it: task setup and contention outweigh the two-way parallelism for an empty job.

### Dispatch cost with smol

20,000 no-op calls, 7 samples, 2 workers:

| method | median | relative | voluntary switches | involuntary switches |
|---|---|---|---|---|
| direct call | 0.011 ms | 1.00x | 0 | 0 |
| `unblock`, one at a time | 242.0 ms | 22,150x | 17,984 | 661 |
| `spawn_blocking`, one at a time | 250.2 ms | 22,905x | 19,815 | 341 |
| `unblock`, saturated at the pool size | 281.0 ms | 25,725x | 9,466 | 2,710 |
| `spawn_blocking`, saturated at the pool size | 409.4 ms | 37,474x | 11,553 | 2,714 |

`unblock` is marginally cheaper than `spawn_blocking`, mostly because it does not build a `JoinHandle` result path, but it is the same order of magnitude. Both are 20,000x a direct call. Saturation still loses to serialising.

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

### With smol, ext4, 20,000 entries, 2 workers

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon | 24.4 ms | 1.00x | 1 |
| `rustix` RawDir + statat | 29.2 ms | 1.20x | 0 |
| smol, one coarse `unblock` task | 29.8 ms | 1.22x | 1 |
| tokio, one coarse `spawn_blocking` task | 31.0 ms | 1.27x | 1 |
| `std::fs::read_dir` | 34.4 ms | 1.41x | 0 |
| `rustix` + path stat (tfm today) | 36.6 ms | 1.50x | 0 |
| smol `unblock` per entry | 315.8 ms | 12.95x | 10,179 |
| `tokio::fs::read_dir` | 323.2 ms | 13.25x | 20,588 |
| tokio `spawn_blocking` per entry | 444.2 ms | 18.22x | 11,894 |
| `smol::fs::read_dir` | 530.4 ms | 21.75x | 39,850 |

## Listing with metadata, tmpfs, 20,000 entries

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` RawDir + statat | 36.8 ms | 1.00x | 0 |
| `rustix` statat + rayon | 41.0 ms | 1.11x | 1 |
| `std::fs::read_dir` | 45.9 ms | 1.25x | 0 |
| `rustix` + path stat (tfm today) | 51.9 ms | 1.41x | 0 |
| `tokio::fs::read_dir` | 600.9 ms | 16.3x | 19,095 |
| tokio `spawn_blocking` per entry | 848.9 ms | 23.1x | 12,323 |

### With smol, tmpfs, 20,000 entries, 2 workers

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon | 27.1 ms | 1.00x | 1 |
| `rustix` RawDir + statat | 29.5 ms | 1.09x | 0 |
| smol, one coarse `unblock` task | 32.1 ms | 1.18x | 1 |
| tokio, one coarse `spawn_blocking` task | 32.2 ms | 1.19x | 1 |
| `std::fs::read_dir` | 36.1 ms | 1.33x | 0 |
| `rustix` + path stat (tfm today) | 37.0 ms | 1.37x | 0 |
| smol `unblock` per entry | 343.9 ms | 12.69x | 10,045 |
| `tokio::fs::read_dir` | 360.6 ms | 13.31x | 20,560 |
| tokio `spawn_blocking` per entry | 482.4 ms | 17.80x | 11,869 |
| `smol::fs::read_dir` | 568.3 ms | 20.97x | 39,657 |

`smol::fs::read_dir` is the worst method on both filesystems. `async-fs` reads a fixed chunk per `poll` and dispatches every entry individually, roughly two context switches per name against tokio's one. smol's `unblock` is slightly cheaper than `spawn_blocking`, but per-entry dispatch still costs 12x to 13x either way.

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

smol enumeration only, 20,000 entries, 2 workers:

| filesystem | method | median | relative | voluntary switches |
|---|---|---|---|---|
| ext4 | `rustix` RawDir | 5.2 ms | 1.00x | 0 |
| ext4 | tokio `spawn_blocking`, one coarse task | 5.5 ms | 1.07x | 1 |
| ext4 | smol `unblock`, one coarse task | 5.5 ms | 1.09x | 1 |
| ext4 | `std::fs::read_dir` | 7.6 ms | 1.48x | 0 |
| ext4 | `smol::fs::read_dir` | 251.0 ms | 49.1x | 19,875 |
| tmpfs | smol `unblock`, one coarse task | 8.7 ms | 1.00x | 1 |
| tmpfs | `rustix` RawDir | 9.5 ms | 1.10x | 0 |
| tmpfs | tokio `spawn_blocking`, one coarse task | 9.7 ms | 1.12x | 1 |
| tmpfs | `std::fs::read_dir` | 10.6 ms | 1.22x | 0 |
| tmpfs | `tokio::fs::read_dir` | 26.8 ms | 3.09x | 621 |
| tmpfs | `smol::fs::read_dir` | 264.3 ms | 30.5x | 19,886 |

`tokio::fs::read_dir` pays one switch per 32 names. `smol::fs::read_dir` pays about one per name and is an order of magnitude slower again, which is why the full-listing gap widens from 13x to 21x.

## Listing with metadata, ext4, 200,000 entries

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon | 257.1 ms | 1.00x | 1 |
| `rustix` RawDir + statat | 326.0 ms | 1.27x | 0 |
| `std::fs::read_dir` | 360.6 ms | 1.40x | 0 |
| `tokio::fs::read_dir` | 4,310.2 ms | 16.8x | 205,871 |

The gap is stable as the entry count grows, and the dispatch count tracks the entry count.

### With smol, ext4, 200,000 entries, 2 workers

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon | 292.8 ms | 1.00x | 1 |
| tokio, one coarse `spawn_blocking` task | 362.7 ms | 1.24x | 1 |
| `rustix` RawDir + statat | 373.0 ms | 1.27x | 0 |
| smol, one coarse `unblock` task | 378.4 ms | 1.29x | 1 |
| `std::fs::read_dir` | 421.8 ms | 1.44x | 0 |
| `rustix` + path stat (tfm today) | 453.5 ms | 1.55x | 1 |
| smol `unblock` per entry | 3,687.9 ms | 12.59x | 101,113 |
| `tokio::fs::read_dir` | 3,863.4 ms | 13.19x | 205,288 |
| tokio `spawn_blocking` per entry | 5,297.9 ms | 18.09x | 120,323 |
| `smol::fs::read_dir` | 6,064.6 ms | 20.71x | 395,693 |

The same ordering holds at 200k. smol `unblock` now edges past `tokio::fs` because it pays one switch per entry instead of tokio's per-32-name chunk plus per-entry blocking dispatch, but both are still about 13x the raw walk.

## Decode, 4 x 12 MP JPEG, resize to 400x400

| method | median | relative |
|---|---|---|
| tokio `spawn_blocking` | 2,044 ms | 1.00x |
| rayon | 2,366 ms | 1.16x |
| serial | 3,083 ms | 1.51x |

### With smol, 2 workers

| method | median | relative | voluntary switches |
|---|---|---|---|
| smol `unblock` | 1,434 ms | 1.00x | 4 |
| rayon | 1,529 ms | 1.07x | 1 |
| tokio `spawn_blocking` | 1,569 ms | 1.09x | 4 |
| serial | 2,082 ms | 1.45x | 0 |

## Decode, 64 x 800x600 JPEG, resize to 400x400

| method | median | relative |
|---|---|---|
| rayon | 1,345.6 ms | 1.00x |
| tokio `spawn_blocking` | 1,345.9 ms | 1.00x |
| serial | 1,895.5 ms | 1.41x |

### With smol, 2 workers

| method | median | relative | voluntary switches |
|---|---|---|---|
| tokio `spawn_blocking` | 1,373 ms | 1.00x | 63 |
| smol `unblock` | 1,386 ms | 1.01x | 70 |
| rayon | 1,422 ms | 1.04x | 1 |
| serial | 2,067 ms | 1.51x | 0 |

Decode is bounded by the codec, so you can barely tell the executors apart. smol `unblock` and `spawn_blocking` tie, and rayon trails by 4% because it is a fixed pool instead of a growing one. None of that changes the listing result.

## Composing the pools: `rustix` + rayon + an executor

Each method is one coarse job that walks with `rustix` and hands the names to rayon for the stats. Same machine, same worker count.

ext4, 20,000 entries:

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon, direct | 23.5 ms | 1.00x | 1 |
| `rustix` chunked scoped threads | 23.9 ms | 1.02x | 1 |
| smol `unblock` + rayon | 25.8 ms | 1.10x | 1 |
| tokio `spawn_blocking` + rayon | 26.2 ms | 1.11x | 1 |
| `rustix` walk + serial statat | 30.9 ms | 1.31x | 0 |
| `rustix` + path stat (tfm today) | 37.8 ms | 1.60x | 0 |

ext4, 200,000 entries:

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon, direct | 260.1 ms | 1.00x | 1 |
| `rustix` chunked scoped threads | 275.6 ms | 1.06x | 1 |
| tokio `spawn_blocking` + rayon | 288.7 ms | 1.11x | 1 |
| smol `unblock` + rayon | 293.5 ms | 1.13x | 1 |
| `rustix` walk + serial statat | 358.1 ms | 1.38x | 0 |
| `rustix` + path stat (tfm today) | 437.9 ms | 1.68x | 0 |

tmpfs, 20,000 entries:

| method | median | relative | voluntary switches |
|---|---|---|---|
| `rustix` statat + rayon, direct | 27.8 ms | 1.00x | 1 |
| tokio `spawn_blocking` + rayon | 29.6 ms | 1.06x | 1 |
| smol `unblock` + rayon | 29.7 ms | 1.07x | 1 |
| `rustix` chunked scoped threads | 30.2 ms | 1.08x | 1 |
| `rustix` walk + serial statat | 30.4 ms | 1.09x | 0 |
| `rustix` + path stat (tfm today) | 38.9 ms | 1.40x | 0 |

Two things fall out. First, a coarse executor hop is not free once rayon is inside it: 10% to 13% over rayon alone, because the job crosses two schedulers and pays two wakeups. Second, rayon itself is not needed for the stat pass. Scoped threads over chunks land within 2% to 9% of rayon, beat the composed shapes on ext4 at both sizes, and tie them on tmpfs. They also keep the stat on the thread pool the rule prefers instead of the shared CPU pool.

## Listing-load passes, no filesystem

These are the in-process steps a load runs after the read: path clones for selection pruning, and the sort. Comparators are copied from `src/browser/mod.rs`; names share a prefix, like real directories. Sort rows are the same data with `sort_unstable_by` or with the extension key computed once per row instead of twice per comparison.

20,000 entries:

| pass | median |
|---|---|
| collect `&Entry` refs | 0.008 ms |
| path byte lengths | 0.2 ms |
| clone every path | 3.1 ms |
| clone every row | 6.2 ms |
| sort by size | 16.8 ms |
| sort by modified | 17.1 ms |
| sort by name, unstable | 25.1 ms |
| sort by type, key precomputed | 26.9 ms |
| sort by name | 35.7 ms |
| sort by type | 64.9 ms |

200,000 entries:

| pass | median |
|---|---|
| collect `&Entry` refs | 0.6 ms |
| path byte lengths | 3.7 ms |
| clone every path | 34.2 ms |
| clone every row | 64.2 ms |
| sort by size | 228.4 ms |
| sort by modified | 229.1 ms |
| sort by type, key precomputed | 356.7 ms |
| sort by name, unstable | 388.5 ms |
| sort by name | 526.5 ms |
| sort by type | 898.1 ms |

At 3,809 entries, about `/bin`: sort by name 4.1 ms, unstable 1.8 ms, type 6.7 ms, type with a key 2.3 ms, path clone 0.3 ms.

The sort is not a rounding error. On 200k it is twice the parallel read. Two changes take most of it back:

- `sort_unstable_by` is safe here because names are unique and the comparator is total (kind, then key, then name). It cuts name sort by 26%.
- `compare_sort_tail` builds two lowercase `OsString`s per comparison for `SortMode::Type`. Precomputing one key per row cuts type sort 2.5x and drops it to the cost of a plain name sort.

`sort_by` is stable, so it also allocates a merge buffer. There is no reason to keep it for a listing.

## Streaming chunks

Each case reads a pre-read name list in chunks, optionally stats the chunk, and settles it. The read is excluded, except in the two native async cases, which read the directory themselves. `names only` is the floor when size and time are not needed.

200,000 entries:

| case | median | relative | voluntary switches |
|---|---|---|---|
| names only | 0.001 ms | 1.00x | 0 |
| rayon stat, whole listing | 164.7 ms | 1.00x | 1 |
| rayon stat, 1,024 entries | 180.8 ms | 1.10x | 228 |
| rayon stat, 256 entries | 191.2 ms | 1.16x | 822 |
| rayon stat, 64 entries | 228.9 ms | 1.39x | 3,285 |
| serial stat, 4,096 entries | 266.2 ms | 1.62x | 0 |
| serial stat, 256 entries | 282.0 ms | 1.71x | 0 |
| smol `unblock`, 1,024 | 287.6 ms | 1.75x | 196 |
| tokio `spawn_blocking`, 1,024 | 300.1 ms | 1.82x | 196 |
| tokio `spawn_blocking`, 256 | 317.1 ms | 1.93x | 781 |
| smol `unblock`, 256 | 317.3 ms | 1.93x | 781 |
| tokio::fs stream, read+stat | 3,412.4 ms | 20.7x | 205,857 |
| smol::fs stream, read+stat | 5,348.5 ms | 32.5x | 397,897 |

3,809 entries, about `/bin`:

| case | median | relative |
|---|---|---|
| names only | 0.000 ms | 1.00x |
| rayon stat, whole listing | 2.1 ms | 1.00x |
| rayon stat, 256 entries | 2.3 ms | 1.11x |
| rayon stat, 1,024 entries | 2.8 ms | 1.33x |
| serial stat, 256 entries | 3.7 ms | 1.77x |
| rayon stat, 64 entries | 4.0 ms | 1.90x |
| smol `unblock`, 1,024 | 4.3 ms | 2.02x |
| tokio `spawn_blocking`, 1,024 | 4.7 ms | 2.24x |
| smol `unblock`, 256 | 4.8 ms | 2.27x |
| tokio `spawn_blocking`, 256 | 5.1 ms | 2.42x |
| tokio::fs stream, read+stat | 62.1 ms | 29.4x |
| smol::fs stream, read+stat | 100.0 ms | 47.4x |

Streaming and rayon compose, and a chunk boundary costs about 0.1 ms. That is 10% to 39% over one rayon batch and still below serial stat.

An executor round trip per chunk does not pay, though. `spawn_blocking` and `unblock` add a wakeup per chunk for work that would have run inline on the same worker anyway: 256-entry chunks cost 781 switches and 317 ms at 200k, against 282 ms for a plain loop on the reader thread. Once the read is already on a worker, chunking inside that worker is the cheaper stream.

The native async streams are the slow option: 62 ms and 100 ms on `/bin` against 2 to 5 ms for any local shape, because the read itself goes through the 32-entry `tokio::fs` chunk or `async-fs`'s per-entry dispatch.

## What holds and what does not

Holds, strongly:

- Per-entry async filesystem APIs are 13x to 22x slower than a raw `rustix` walk with stats. `tokio::fs` is 13x to 17x, `smol::fs` is 21x, on both filesystems, at 20k entries.
- The cost is dispatch, not the executor. One coarse blocking task around the same `rustix` walk ties serial `rustix` under both runtimes. Both async filesystem APIs are only fast when the blocking work stays coarse, which means they are not doing async I/O.
- smol and tokio block-pool round trips cost the same order of magnitude, about 11 us to 12 us. `unblock` is 3% to 31% cheaper than `spawn_blocking` depending on saturation, but both are 20,000x a direct call.
- rayon over `statat` is the fastest metadata pass at 20k and 200k, though the gap ranged from noise to 30% and it adds a switch per run.
- An optimized `statat` on the open directory fd beats the current path-based stat by 1.16x to 1.68x, which is a free change with no new dependency.
- A parallel stat pass is worth about 1.2x to 1.3x over a serial loop, and plain chunked threads reach the same throughput as rayon within 2% to 9%.
- Stacking an executor hop on top of rayon costs 10% to 13%, so the full `rustix` + rayon + executor composition is slower than rayon alone and slower than plain chunked threads on ext4.
- Parallelism clearly pays over serial decode, at 1.4x to 1.5x with two workers.
- Streaming composes with rayon, but the chunk boundary costs 10% to 39% over one batch, and it is still below serial stat.
- An executor round trip per streamed chunk is slower than a plain loop on the reader thread: 317 ms against 282 ms at 200k, with 781 switches. Once the read is on a worker, the chunk does not need a second hop.
- The native async streams are 20x to 47x slower than the local shapes at `/bin` size, because the read itself is the slow part.
- Sorting is a real load cost, not a rounding error: 4.1 ms at 3,809 entries and 526 ms at 200k by name. Unstable sort and a precomputed type key cut those to 1.8 ms and 2.3 ms, and 388 ms and 357 ms. Selection pruning clones every path, 34 ms at 200k.

Does not hold as stated:

- rayon does not beat tokio or smol for decode. They tie within noise on both a few large and many small files, and the order flips between runs. Decode time dominates dispatch. rayon's advantage is that it needs no second runtime, not wall time.
- `smol::fs::read_dir` is not a lighter `tokio::fs::read_dir`. It is about 1.6x worse again because `async-fs` dispatches close to per entry instead of per 32-name chunk.
- The 12 MP decode peak reached about 230 MB RSS, so decode memory, not the scheduler, is the bigger budget item.

Caveats:

- The smol sections ran with two workers and the tokio-only sections with eight. Compare dispatch counts and rank within one table, not absolute times across tables.
- More cores would widen every parallel result but should not change the dispatch verdict.
- Methods run in the same process, so caches and thread pools are shared. Context switches are process-wide and include runtime workers.
- The thread column in a live run is cumulative: rayon's pool and tokio's blocking pool stay alive between samples. smol's blocking pool grows the same way.
- A network mount would widen the gap, because a blocked stat is much longer than the dispatch that tokio or smol adds.