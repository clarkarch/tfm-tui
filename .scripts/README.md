# Scripts

Place throwaway scripts, benchmark harnesses, and temporary diagnostics here.

These files are development aids rather than production code and should not be imported by the `tfm` crate.

## Quality gates

`check-dupes.sh` fails on new production clones and on any count above
`dupe-cap.json`. `production-tree.py` mirrors `src/` without `#[cfg(test)]`
modules so only production code is measured. `check-file-size.py` fails when a
source file grows past its budget in `file-size-budget.json`. Both run in CI and
before the final build. The first needs `jscpd` on `PATH` or in `~/.local/bin`.
Both accept an update mode that rewrites the ratchet from the current counts:
after a split that lowers a ceiling, but it can also raise one when a file grew,
so read the diff before keeping it.

## Icon benchmark

Run the icon benchmark against the optimized artifact:

```sh
cargo run --release --locked --example icon-benchmark
```

The benchmark fails when an uncached glyph raster, cached final-pixel lookup, or 50-icon visible set misses its plan target. Use the release profile because these limits describe the shipped binary, not an unoptimized diagnostic build.

## Search benchmark

The isolated crate in `.scripts/search-benchmark/` compares capped recursive-search lanes. It measures `std::fs::read_dir`, `rustix::fs::RawDir`, and external `fd` with the same match rule, hidden filter, and 200-match cap.

```sh
python3 .scripts/search-benchmark/generate.py target/search-benchmark
cargo build --release --manifest-path .scripts/search-benchmark/Cargo.toml
.scripts/search-benchmark/target/release/tfm-search-benchmark target/search-benchmark
```

Results and caveats are in `.scripts/search-benchmark/results.md`.

## Async benchmark

The isolated crate in `.scripts/async-benchmark/` compares a sync `rustix` plus `rayon` design against `tokio::fs` and `spawn_blocking` for listing and decode. It records wall time, context switches, and thread count, and verifies that every method returns the same entries and bytes.

```sh
cargo build --release --manifest-path .scripts/async-benchmark/Cargo.toml
.scripts/async-benchmark/target/release/tfm-async-benchmark listing target/async-benchmark 20000 on 9 3
.scripts/async-benchmark/target/release/tfm-async-benchmark dispatch 20000 7 2
```

Results and caveats are in `.scripts/async-benchmark/results.md`.

## Cold-cache startup probe

`.scripts/cold-cache.sh` drops dentry and inode caches (page cache too with `MODE=3`) and starts tfm on one path, so a cold `/bin` is reproducible without a reboot. `.scripts/startup-kitty-probe.py` fakes a Kitty terminal and reports time to first frame, settle time, image frames, bytes, and CPU; `.scripts/startup-pty-probe.py` is the plain pty version.

```sh
TIMEFORMAT='%3R s'
time .scripts/cold-cache.sh /bin
python3 .scripts/startup-kitty-probe.py target/release/tfm /bin 12 50 180
```

## Font subset

`.scripts/subset-font.py` regenerates the bundled icon font subset from the manifest and the pinned source font. It needs `pyftsubset` from fontTools on the maintainer machine only. Run `python3 .scripts/subset-font.py --check` before committing a manifest or source font change.
