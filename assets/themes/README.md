# Theme sources

The built-in theme catalog uses two pinned inputs.

- `legacy-dark.json` preserves the 32 dark palettes and ANSI colors from the original TypeScript tfm implementation. It also keeps the old Tokyo Night default exactly.
- `opencode/*.json` contains the reviewed OpenCode theme assets. The generator uses their authored light palettes and their current semantic roles.

The OpenCode assets were copied from `packages/tui/src/theme/assets` at commit `367d24b70aec58e7827f04c47dadf2a9f6802053` of `https://github.com/anomalyco/opencode`.

`.scripts/gen-themes.py` combines these inputs and writes `src/theme/assets.rs`. The running application reads only checked-in Rust data. It does not parse JSON at runtime.
