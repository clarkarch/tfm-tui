# Scripts

Place throwaway scripts, benchmark harnesses, and temporary diagnostics here.

These files are development aids rather than production code and should not be imported by the `tfm` crate.

## Icon benchmark

Run the icon benchmark against the optimized artifact:

```sh
cargo run --release --locked --example icon-benchmark
```

The benchmark fails when an uncached glyph raster, cached final-pixel lookup, or 50-icon visible set misses its plan target. Use the release profile because these limits describe the shipped binary, not an unoptimized diagnostic build.
