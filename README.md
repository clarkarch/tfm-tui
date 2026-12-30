> **Status:** Still in active development.



<h1 align="center">
  <img src="assets/icons/tfm.svg" width="192" alt="tfm logo"><br>
  tfm
</h1>

<p align="center">
Terminal file manager for Linux, written in Rust.
</p>

<img width="1920" height="1080" alt="2026-12-25_16-12-1798185975" src="https://github.com/user-attachments/assets/1f65ea3e-3b42-425b-b4a4-5cdcade16af2" />


## Features

- Mouse: click, rubber-band select, context menus, drag and drop.
- Grid and list views.
- Places sidebar with Home, Recent, Starred, Trash, bookmarks, and devices.
- Tabs, dual pane, and session restore.
- Type-to-search and recursive search.
- Copy, cut, paste, duplicate, rename, bulk rename, and create.
- Trash, restore, permanent delete, and empty trash.
- Undo and redo, with persistent history.
- Preview pane with syntax highlighting, images, and folder previews.
- Browse, extract, and create archives.
- Sudo for privileged operations.
- Embedded terminal.
- Command palette, Settings TUI, themes, and remappable keys.
- ...and many more.

## Requirements

- Linux.
- Prebuilt releases: x86_64 or aarch64 with glibc 2.35 or newer.
- Modern terminal with image support.

## Install

```sh
curl -fsSL https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh | sh
```

Install a pinned release. The release's own script defaults to that tag:

```sh
curl -fsSL https://github.com/clarkarch/tfm-tui/releases/download/v2.0.0/install.sh | sh
```

Choose another directory with `--dir`, or pass any flag through `sh -s --`:

```sh
curl -fsSL https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh | sh -s -- --dir "$HOME/bin"
```

Re-run the installer to upgrade. It verifies SHA-256, smoke-tests the binary, and replaces it atomically without prompts. The installer also registers the desktop entry and icon, and cleans artifacts left by older tfm installers. Pass `--no-desktop` or set `TFM_NO_DESKTOP=1` to skip desktop registration.

Remove the binary and its settings, sessions, and caches, restoring the previous file manager and removing the desktop entry, icons, and FileManager1 activator:

```sh
curl -fsSL https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh | sh -s -- --uninstall
```

Keep settings, sessions, and caches:

```sh
curl -fsSL https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh | sh -s -- --uninstall --keep-data
```

Install from source instead, then register the desktop entry and icon:

```sh
cargo install --locked tfm-tui
tfm desktop install
```

## Build

Needs Rust 1.99.1 (pinned by `rust-toolchain.toml`).

```sh
git clone https://github.com/clarkarch/tfm-tui.git
cd tfm-tui
cargo build --release --locked
cp target/release/tfm ~/.local/bin/
```

## Usage

```sh
tfm [OPTIONS] [PATH]
```

- `PATH` open a folder or file.
- `-h`, `--help` show help.
- `-v`, `--version` show version.
- `-d`, `--debug` verbose diagnostics.
- `-c FILE`, `--config FILE` use a config file.
- `--` treat the rest as a path.

Commands:

- `tfm desktop install` register the desktop entry and icon.
- `tfm desktop uninstall` restore the previous default and remove owned desktop files.
- `tfm default-filemanager [status|set|unset|forget|service-install|service-remove]` manage the default folder handler and its FileManager1 activator. `set` makes tfm the default for folders and installs the activator; `unset` restores the recorded previous handler; `forget` clears only the answer so the startup prompt asks again.

## Keys

- `enter` open · `f2` rename · `alt+p` preview · `f1` help · `escape` menu
- `ctrl+p` or `ctrl+shift+p` command palette · `ctrl+q` quit
- `ctrl+c` / `ctrl+x` / `ctrl+v` / `ctrl+d` copy, cut, paste, duplicate
- `ctrl+z` / `ctrl+shift+z` undo, redo
- `delete` trash · `shift+delete` delete forever · `alt+enter` properties
- `ctrl+alt+tab` switch pane · `ctrl+shift+d` dual pane ·
  `ctrl+alt+c` / `ctrl+alt+m` copy or move to other pane
- `ctrl+t` / `ctrl+w` new or close tab
- `backspace` parent · `alt+left` / `alt+right` history
- `alt+home` home · `ctrl+l` path
- `ctrl+h` hidden files · `ctrl+b` sidebar · `ctrl+g` grid/list
- `ctrl+=` / `ctrl+-` zoom · `ctrl+f` search · `f5` or `ctrl+r` refresh
- `arrows` move · `space` select · `ctrl+a` select all
- `shift+arrows` extend selection · `ctrl+n` new file ·
  `ctrl+shift+n` new folder

All keys are remappable. Presets also cover Explorer, Finder, Nautilus,
Dolphin, Thunar, and Yazi.

## Config

`$XDG_CONFIG_HOME/tfm/config.toml`, or `~/.config/tfm/config.toml`.
See [`config.example.toml`](config.example.toml).

## Limits

- Linux only.
- Cross-app drag and drop is kitty-only.

## License

[MIT](LICENSE)
