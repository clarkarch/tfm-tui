# Listing benchmark

This isolated crate compares filesystem listing and recursive walking candidates without adding them to tfm's production dependencies.

Candidates:

- `std::fs::read_dir`
- `rustix::fs::Dir`
- `rustix::fs::RawDir`, with a 32 KiB caller-owned buffer
- `walkdir`
- `ignore`, sequential and parallel
- `jwalk`, serial and Rayon
- `scandir`
- external `fd`

The benchmark measures enumeration and optional metadata reads. It does not include sorting, rendering, watcher overhead, or UI work.

## Generate the test tree

The generated tree lives on the same ext4 filesystem as the repository:

```sh
python3 .scripts/listing-benchmark/generate.py target/listing-benchmark
```

It creates:

- `wide`, with 100,000 files in one directory
- `balanced`, with 2,304 directories and 73,472 files
- `deep`, with 512 nested directories and 8,192 files

## Run

Build once in release mode:

```sh
cargo build --release --manifest-path .scripts/listing-benchmark/Cargo.toml
```

Then choose a workload. The last two arguments are sample count and warmup count.

```sh
.scripts/listing-benchmark/target/release/tfm-listing-benchmark direct target/listing-benchmark/wide 9 2
.scripts/listing-benchmark/target/release/tfm-listing-benchmark direct-metadata target/listing-benchmark/wide 9 2
.scripts/listing-benchmark/target/release/tfm-listing-benchmark tree target/listing-benchmark/balanced 9 2
.scripts/listing-benchmark/target/release/tfm-listing-benchmark tree-metadata target/listing-benchmark/balanced 5 1
```

The output includes the median, minimum, maximum, and relative median for every candidate.

## Interpretation

These are warm-cache benchmarks. Run them repeatedly and use a real directory from the target machine before making a product decision. Filesystem type, directory fanout, metadata needs, CPU count, and process startup costs all change the ranking.

## Buffer size

`RawDir` writes into a buffer the caller owns, so the buffer size is a tunable. It is not worth tuning: every size from 32 KiB to 1 MiB measures within noise, and 8 KiB is slightly worse. The measurements are in `results.md`. To re-run the experiment, add `Method` entries that call `run_rustix_raw_dir_with_buffer` with another size.
