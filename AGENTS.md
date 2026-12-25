# tfm: the Rust rewrite

`tfm` is a GUI like terminal file manager written in Rust using the OpenTUI fork. This branch is the Rust rewrite of the original TypeScript implementation.

## Rules

- Use Rust and the `opentui` fork crates. `Cargo.toml` names the fork tag and `Cargo.lock` pins its commit, so the tag is written down in one place; the API remains `opentui::…`.
- Every mutable state machine must use a tagged enum with one owner and one transition owner. Invalid combinations must be unrepresentable. Keep state fields private. Do not use parallel booleans, magic sentinels, or nullable fields that stand for several phases.
- Never use `Rc`, `Cell`, or `RefCell` for domain state. Put OpenTUI-required interior mutability in a named adapter at the framework boundary and keep it out of domain modules. Use `Arc` and `Mutex` only for genuine cross-thread ownership, with narrow lock scopes.
- Before implementing a stateful subsystem, name its states, events, and invariants in module docs. Every transition and invariant needs an observable test. Do not weaken these rules or add exceptions without explicit approval.
- Prefer crate features, `opentui::testing::TestApp`, and `std` over custom equivalents.
- Do not spawn an external process for work the code can do in process. Helper processes consistently lose: startup cost, path serialization, exit-code branching, and child lifecycle handling. Spawn one only for a real capability the crates cannot provide (for example `ffmpeg` decoding or `gio` mounts), and say why in the plan or comment.
- Do not use an async runtime. No `tokio`, no `futures`, and no `async fn` at domain or effect boundaries, so the opentui `tokio` feature stays off even though the run rule prefers crate features. `.scripts/async-benchmark/results.md` records why: a dispatch per entry made `tokio::fs` 13x to 18x slower than a raw walk. Adding tokio later needs explicit approval plus a plan naming the subsystem and why bounded worker pools cannot carry it.
- Use `rustix` for every filesystem call and batch it. Read with `RawDir` over one caller-owned buffer, and stat with `statat` or `statx` on the open directory fd instead of re-resolving a path per entry.
- Put CPU-heavy work on `rayon` in a bounded custom pool, in chunks rather than `par_bridge`. Keep blocking syscalls off that pool. Work that leaves the UI thread runs on the subsystem's own bounded worker pool and returns as an event, with one syscall loop per job and never one job per syscall.
- A blocked syscall is not cancellable, so settle late results with a generation or token instead of expecting abort to stop the work.
- Treat warnings as errors. Do not use blanket lint allowances. Any exception must be narrow and explain why.
- Do not add unsafe code or unchecked casts. Keep unchecked indexing and panicking unwraps in tests only. Use typed errors and `Result` instead.
- If the fork API is missing something, fix `clarkarch/opentui-fork`, tag a release, and update `Cargo.toml`. Do not work around it here.

## Checks

```sh
cargo build --release --locked
cargo test --locked --all-targets
cargo test --locked --test rustix_purity
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
```

A release build is `target/release/tfm`. Linux links the native artifact committed in the fork dependency, so it needs no extra step. Other platforms fetch it with the fork's `packages/rust/scripts/fetch-native.sh` and set `OPENTUI_LIB_DIR` to the directory it prints.
