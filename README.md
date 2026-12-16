<p align="center"><img src="assets/logo.png" alt="Ropy Logo" width="20%"></p>

<h2 align="center"><em><strong>R</strong>opy <strong>O</strong>rganizes <strong>P</strong>revious <strong>Y</strong>anks</em></h2>

<p align="center">
<a href="https://github.com/weihyo/ropy/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
<a href="https://github.com/weihyo/ropy/releases"><img src="https://img.shields.io/github/v/release/weihyo/ropy" alt="Release"></a>
<a href="https://rust-lang.org"><img src="https://img.shields.io/badge/language-Rust-orange" alt="Language"></a>
<br>
<a href="https://github.com/weihyo/ropy"><img src="https://img.shields.io/github/stars/weihyo/ropy?style=social" alt="Stars"></a>
<a href="https://github.com/weihyo/ropy/issues"><img src="https://img.shields.io/github/issues/weihyo/ropy" alt="Issues"></a>
</p>

<p align="center">Cross-platform, lightweight clipboard manager written in Rust and GPUI.</p>

<p align="center">English | <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/ropy-images/main/screenshots/2026-12-15/ropy-hero.png" alt="Ropy clipboard history in a light list and a dark grid" width="80%">
</p>

## Features

- Native desktop application built with Zed's GPUI.
- Cross-platform support for Windows, macOS, and Linux (X11 and native [Wayland](docs/wayland.md)), with compositor-dependent clipboard and shortcut capabilities.
- Tracks text, rich text (HTML/RTF), image, and file path clipboard history with content-based deduplication.
- Switchable list and grid layout modes for browsing history.
- Search all saved records with case-sensitive and whole-word options, even before you scroll to them.
- Favorite and pin records; automatic cleanup preserves pinned and favorited items.
- Preview text and images via configurable hover delay or by holding `Space`.
- Configurable global hotkey, theme, language, autostart, and confirm mode.
- System tray integration plus in-app update check, download, and install flow.

## Installation

Download pre-built binaries from [Releases](https://github.com/weihyo/ropy/releases), or install via a package manager below.

### macOS

Install with the self-hosted [Homebrew tap](https://github.com/weihyo/homebrew-tap) (`brew upgrade --cask ropy` to update; updates are managed by Homebrew, while in-app update checks remain available):

```sh
brew install --cask weihyo/tap/ropy
```

For a manual DMG install, verify that you trust the download source and drag `Ropy.app` to Applications.

> [!NOTE]
> Current releases are unsigned and not notarized. The Homebrew Cask removes `com.apple.quarantine` automatically; for manual DMG installs, allow Ropy in **System Settings → Privacy & Security** or run:
>
> ```sh
> xattr -r -d com.apple.quarantine /Applications/Ropy.app
> ```
>
> Prefix with `sudo` if you see a permission error.

### Windows

Install with [Scoop](https://scoop.sh/) (`scoop update ropy` to update; Ropy detects standard Scoop installations and leaves updates to Scoop, while in-app update checks remain available):

```powershell
scoop bucket add extras
scoop install ropy
```

### Linux (X11 and Wayland)

- **Arch Linux (x86_64)**: Install [`ropy-bin` from AUR](https://aur.archlinux.org/packages/ropy-bin). See the [Arch installation guide](packaging/aur/README.md#install-from-aur) for commands.
- **Wayland**: Current source supports native Wayland without XWayland or `DISPLAY` (check release notes for pre-built binaries) and opens the window via `ropy --show`. Native clipboard capture uses `data-control` events, so two image-only copies can be recorded even when they offer identical formats. Without data-control, Ropy tries an available X11 display at startup. Auto-paste requires `virtual-keyboard`; native Sway is tested, while GNOME, KDE, and Niri are unvalidated. See the [Wayland guide](docs/wayland.md) for activation, floating rules, and capability limits.

### Build from source

See [Development](docs/development.md) for prerequisites, locked source builds, Make targets, and optional Git hooks. Source builds reflect the current checkout rather than a specific release.

## Usage

Ropy starts hidden in the system tray and records clipboard history. Use the global hotkey or the tray icon to open the history window.

### Search and preview

Scroll down in the list or grid to load older records automatically. By default, Ropy keeps 200 ordinary records. Pinned records and favorites don’t count toward the [storage limit](docs/configuration.md#history-retention).

1. Press `/` to search. Turn on **Whole word** to match `review` in `Design review` but not in `preview`. You can also match case or filter by content type.
2. In the search box, press `Enter` to return to the results without clearing your search. Use `Up`/`Down` or `J`/`K` to select a record.
3. Hold `Space` to preview the selected record. Release it to close the preview.

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/ropy-images/main/screenshots/2026-12-15/ropy-search-preview.png" alt="Search results for “review” with the full meeting agenda open beside the selected note" width="80%">
</p>

### Confirm and manage records

- In the results, press `Enter` to confirm the selection or `1`–`5` to confirm a numbered record.
- Press `Shift+Enter` to paste as plain text when a rich-text record is selected.
- In grid mode, use `H`/`L` to move between columns.
- Press `F` to add or remove a favorite. Press `Delete` or `D` to delete the selected record.
- Use row actions to pin records so they are excluded from storage cleanup.
- Choose between `copy_to_clipboard` and `paste_immediately` confirm modes in Settings.

History shortcuts can be [customized in Settings or Help](docs/keybindings.md), including disabling individual aliases such as `D` for deletion. Use [custom themes](docs/themes.md) to preview, duplicate and edit a palette without changing bundled themes.

## Documentation

Use the [documentation index](docs/README.md) to find user guides, development and testing commands, architecture, release acceptance and historical measurements. Start with [configuration and recovery](docs/configuration.md) for settings files or load errors, or [Contributing](CONTRIBUTING.md) to submit a change.

## Limitations and scope

- The system clipboard does not expose the original application source for copied items.
- Plugin/extension system: no current plans — Ropy focuses on simplicity and small footprint.
- Cloud sync: not supported at this time.
- Full command-line history management: Ropy is primarily a GUI application; Linux `ropy --show` opens that GUI.

## Acknowledgements

- Inspired by clipboard managers such as Ditto, Maccy and CopyQ.
- Thanks to the Rust community and all upstream projects used by Ropy: [GPUI Kit](https://github.com/longbridge/gpui-kit), [clipkit](https://github.com/weihyo/clipkit), [redb](https://github.com/cberner/redb) and others.

## Star History

<a href="https://www.star-history.com/?repos=weihyo%2Fropy&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&legend=top-left" />
 </picture>
</a>
