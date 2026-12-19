<p align="center"><img src="assets/logo.svg" alt="Ropy Logo" width="20%"></p>

<h2 align="center"><em><strong>R</strong>opy <strong>O</strong>rganizes <strong>P</strong>revious <strong>Y</strong>anks</em></h2>

<p align="center">
<a href="https://github.com/weihyo/ropy/releases"><img src="https://img.shields.io/github/v/release/weihyo/ropy" alt="Release"></a>
<a href="https://github.com/weihyo/ropy/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
<a href="https://github.com/weihyo/ropy"><img src="https://img.shields.io/github/stars/weihyo/ropy" alt="Stars"></a>
</p>

<p align="center">Cross-platform native clipboard manager written in Rust and GPUI.</p>

<p align="center">English | <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/ropy-images/main/screenshots/2026-12-15/ropy-hero.png" alt="Ropy clipboard history in a light list and a dark grid" width="80%">
</p>

## Features

- Tracks text, rich text (HTML/RTF), images, and file paths with content-based deduplication.
- Switchable list and grid layouts, with full-history search (case-sensitive, whole-word, and content-type filters).
- Hover or hold `Space` to preview text and images; pin or favorite records to keep them out of automatic cleanup.
- Runs on macOS, Windows, and Linux (X11 and native [Wayland](docs/wayland.md), compositor-dependent), with system tray integration and in-app updates.
- Configurable global hotkey, history shortcuts, custom themes, language, autostart, and confirmation mode.

## Installation

Download pre-built binaries from [Releases](https://github.com/weihyo/ropy/releases), or install via a package manager below.

### macOS

Choose one channel from the [Homebrew tap](https://github.com/weihyo/homebrew-tap):

| Channel | Install | Upgrade |
| --- | --- | --- |
| Stable | `brew install --cask weihyo/tap/ropy` | `brew upgrade --cask ropy` |
| Prereleases and newer stable releases | `brew install --cask weihyo/tap/ropy@prerelease` | `brew upgrade --cask ropy@prerelease` |

Both Casks install `Ropy.app`. To switch channels, quit Ropy, run `brew uninstall --cask ropy` or `brew uninstall --cask ropy@prerelease` for the installed channel, then install the other one. Uninstalling keeps your history and settings.

> [!NOTE]
> Current releases are unsigned and not notarized. Homebrew Cask removes `com.apple.quarantine` automatically. For manual DMG installs, verify the download source, drag `Ropy.app` to Applications, and allow Ropy in **System Settings → Privacy & Security** or run (prefix with `sudo` on permission errors):
>
> ```sh
> xattr -r -d com.apple.quarantine /Applications/Ropy.app
> ```

### Windows

Install with [Scoop](https://scoop.sh/) (`scoop update ropy` to update):

```powershell
scoop bucket add extras
scoop install ropy
```

### Linux (X11 and Wayland)

- **Arch Linux (`x86_64`)**: Install [`ropy-bin`](https://aur.archlinux.org/packages/ropy-bin) for stable releases or `ropy-prerelease-bin` to include prereleases; see the [Arch installation guide](packaging/aur/README.md#install-from-aur).
- **Wayland**: Current source supports native Wayland without XWayland or `DISPLAY` (open with `ropy --show`; check release notes for pre-built binaries). Background capture and immediate paste depend on compositor protocols — native Sway is tested, while GNOME, KDE, and Niri are unvalidated. See the [Wayland guide](docs/wayland.md) for activation, floating rules, and capability limits.

Package-manager installs update through their package manager, while in-app update checks remain available. To build from source, see [Development](docs/development.md) (source builds reflect the current checkout rather than a specific release).

## Usage

Ropy starts hidden in the system tray and records clipboard history (200 ordinary records by default; pinned and favorited items do not count toward the [storage limit](docs/configuration.md#history-retention)). Open the history window with your global hotkey, the tray icon, or `ropy --show` on Linux, and scroll down to load older records automatically.

1. Press `/` to search all saved records, with options for case sensitivity, whole-word matching, and content-type filters.
2. Press `Enter` in the search box to return to results without clearing your search, then select with `Up`/`Down` or `J`/`K` (`H`/`L` across grid columns).
3. Hold `Space` to preview the selected record; release to close.
4. Press `Enter` (or `1`–`5`) to confirm, or `Shift+Enter` to paste rich text as plain text.

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/ropy-images/main/screenshots/2026-12-15/ropy-search-preview.png" alt="Search results for “review” with the full meeting agenda open beside the selected note" width="80%">
</p>

Switch between copying to the clipboard and pasting immediately in Settings. Open **Help** in the app or read [History shortcuts](docs/keybindings.md) for all shortcuts and customization, and see [Custom themes](docs/themes.md) to create or edit palettes.

## Documentation

- [Configuration and recovery](docs/configuration.md): settings file paths, confirmation modes, retention limits, and load-error recovery
- [History shortcuts](docs/keybindings.md): full shortcut list, customization, and conflict handling
- [Custom themes](docs/themes.md): personal palette files, live editing, and reload/fallback behavior
- [Native Wayland support](docs/wayland.md): activation, floating rules, and compositor capability limits
- [Development](docs/development.md) and [Contributing](CONTRIBUTING.md): building from source, tests, and PR workflow
- [Documentation index](docs/README.md): architecture, release acceptance, and benchmarks

## Limitations and scope

- Source application is not recorded: system clipboards do not expose which app copied an item.
- No plugin or extension system is planned; Ropy focuses on simplicity and a small footprint.
- Cloud sync is not supported at this time.
- GUI-first: no full CLI history management (`ropy --show` on Linux opens the GUI).

## Acknowledgements

- Inspired by clipboard managers such as Ditto, Maccy, and CopyQ.
- Thanks to the Rust community and upstream projects used by Ropy: [GPUI Kit](https://github.com/longbridge/gpui-kit), [clipkit](https://github.com/weihyo/clipkit), [redb](https://github.com/cberner/redb), and others.

## Star History

<a href="https://www.star-history.com/?repos=weihyo%2Fropy&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&legend=top-left" />
 </picture>
</a>
