# Async benchmark

Tests one claim: a sync `rustix` plus `rayon` design beats a `tokio::fs` or `smol::fs` design for tfm's file work. The harness is isolated, so none of these crates lands in the production manifest.

smol runs on its own multi-threaded `Executor` pinned to the same worker count as rayon and tokio. Its blocking pool is the `blocking` crate's global pool, gated by a semaphore to the same worker count, so no method gets extra threads.

Modes:

- `listing <root> <entries> <metadata> <samples> <warmups>`: create a one-directory tree if missing, then time each enumeration method. `metadata` is `on` or `off`.
- `decode <dir> <images> [width] [height] <samples> <warmups>`: generate JPEGs if missing, then time decode plus resize.
- `dispatch <count> <samples> <warmups>`: time blocking-pool round trips against plain calls.
- `overhead <root> <entries> <samples> <warmups>`: time the in-process load passes with no filesystem, so path clones and each sort comparator stand alone.
- `stream <root> <entries> <samples> <warmups>`: time chunked settle strategies over a pre-read name list, with and without rayon, so the per-chunk boundary cost stands alone.

Every method is verified against the others for entry count and byte total. Each sample also records process-wide involuntary and voluntary context switches and the thread count, which is where the cost difference actually shows up.

Run it against both filesystems, because a warm ext4 stat is slower than tmpfs and therefore flatters tokio and smol:

```sh
cargo build --release --manifest-path .scripts/async-benchmark/Cargo.toml
target/release/tfm-async-benchmark listing target/async-benchmark 20000 on 9 3
target/release/tfm-async-benchmark listing /tmp/opencode/async-benchmark 20000 on 9 3
target/release/tfm-async-benchmark decode /tmp/opencode/async-benchmark-assets 4 4000 3000 5 1
target/release/tfm-async-benchmark dispatch 20000 7 2
target/release/tfm-async-benchmark overhead target/async-benchmark 20000 9 3
target/release/tfm-async-benchmark stream target/async-benchmark 20000 9 3
```

Results are in `results.md`.

Both pools are capped to the core count, so the comparison stays about overhead, not about who may use more threads.