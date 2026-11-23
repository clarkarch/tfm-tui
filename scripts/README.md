# Scripts

Place throwaway scripts, benchmark harnesses, and temporary diagnostics here.

These files are development aids rather than production code and should not be imported by the `tfm` crate.

## Icon benchmark

Run the icon benchmark against the optimized artifact:

```sh
cargo run --release --locked --example icon-benchmark
```

The benchmark fails when an uncached glyph raster, cached final-pixel lookup, or 50-icon visible set misses its plan target. Use the release profile because these limits describe the shipped binary, not an unoptimized diagnostic build.

## Search benchmark

The isolated crate in `scripts/search-benchmark/` compares capped recursive-search lanes. It measures `std::fs::read_dir`, `rustix::fs::RawDir`, and external `fd` with the same match rule, hidden filter, and 200-match cap.

```sh
python3 scripts/search-benchmark/generate.py target/search-benchmark
cargo build --release --manifest-path scripts/search-benchmark/Cargo.toml
scripts/search-benchmark/target/release/tfm-search-benchmark target/search-benchmark
```

Results and caveats are in `scripts/search-benchmark/results.md`.
