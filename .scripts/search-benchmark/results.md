# Capped search benchmark results

Measured on 2026-11-23 from release builds. Every lane uses the same
case-insensitive substring rule, hidden filter, and 200-match cap. A match is
stat'ed, because building a result entry needs its size and time. `fd` results
are stat'ed after the process returns. External `fd` uses
`--fixed-strings --ignore-case --absolute-path --max-results 200`.

Medians in milliseconds, relative to `std::fs::read_dir` in the same row.

| Tree | Query | std | rustix `RawDir` | `fd` |
|---|---|---:|---:|---:|
| 100 files | `needle` (0) | 0.038 | 0.027 | 18.123 |
| 16.6k files | `needle` (cap reached) | 1.653 | 1.571 | 27.808 |
| 16.6k files | `rare` (4) | 8.471 | 6.476 | 42.346 |
| 16.6k files | `nomatch` | 8.097 | 7.295 | 42.817 |
| 2.3k files, depth 256 | `needle` (4) | 3.941 | 1.452 | 45.413 |
| 2.3k files, depth 256 | `rare` (2) | 3.626 | 1.557 | 44.808 |
| 2.3k files, depth 256 | `nomatch` | 3.837 | 1.580 | 44.190 |

All three lanes returned the same match counts on every verified case.

The earlier full-tree benchmark in `.scripts/listing-benchmark/results.md` points
the same way at real scale: on `/usr` (542k entries) `rustix::fs::RawDir` took
499.6 ms against `fd` at 1,165.5 ms.

## Result

- `rustix::fs::RawDir` wins every search case, including the cap-reached and
  tiny-folder cases.
- `fd` never wins once process startup and path serialization are counted.
- The gap to `std::fs::read_dir` is 10 to 63 percent, largest on deep trees.
- `fd` still offers ignore-file pruning and a parallel walk, so it may matter on
  a cold, huge, ignored-heavy tree, but the baseline does not need the process.
- Cancellation is simpler without a child process: an atomic flag between
  entries is enough.

## Caveats

- Warm cache only. A cold-cache run would spend most of its time in the block
  layer and would narrow every gap.
- The generated trees contain no `.gitignore`, `.ignore`, or `.fdignore` files,
  so `fd` gets no pruning advantage here.
- `fd` is parallel; a future built-in parallel walker could close some of the
  deep-tree gap, but would add scheduling and result-merge complexity.
- Run the harness on the target machine before changing the decision:

```sh
python3 .scripts/search-benchmark/generate.py target/search-benchmark
cargo build --release --manifest-path .scripts/search-benchmark/Cargo.toml
.scripts/search-benchmark/target/release/tfm-search-benchmark target/search-benchmark
```