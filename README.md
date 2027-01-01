<p align="center"><img src="assets/logo.svg" alt="Ropy Logo" width="20%"></p>

<h2 align="center"><em><strong>R</strong>opy <strong>O</strong>rganizes <strong>P</strong>revious <strong>Y</strong>anks</em></h2>

<p align="center">
<a href="https://github.com/weihyo/ropy/releases"><img src="https://img.shields.io/github/v/release/weihyo/ropy" alt="Release"></a>
<a href="https://github.com/weihyo/ropy/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
<a href="https://github.com/weihyo/ropy"><img src="https://img.shields.io/github/stars/weihyo/ropy" alt="Stars"></a>
</p>

<p align="center">Cross-platform native clipboard manager written in Rust and GPUI.</p>

<p align="center"><a href="https://ropy.weihyo.dev/">Website</a> | English | <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/images/main/ropy/hero.png" alt="Ropy clipboard history in a light list and a dark grid" width="80%">
</p>

## Features

- [Choose which formats to save](docs/configuration.md#clipboard-formats): plain text, rich text, images, and file paths. Ropy removes duplicates.
- List and grid layouts with full-history search and filters.
- Preview, pin, and favorite records.
- Native macOS, Windows, and Linux support, with system tray integration.
- Custom shortcuts, themes, languages, autostart, and confirmation modes.

## Installation

Download pre-built binaries from [Releases](https://github.com/weihyo/ropy/releases), or install via a package manager below. Package-manager installs update through their package manager; in-app update checks remain available.

### macOS

Prebuilt macOS packages and Homebrew Casks support Apple Silicon (`arm64`); Intel Macs can [build from source](docs/development.md). Choose one channel from the [Homebrew tap](https://github.com/weihyo/homebrew-tap):

| Channel | Install | Upgrade |
| --- | --- | --- |
| Stable | `brew install --cask weihyo/tap/ropy` | `brew upgrade --cask ropy` |
| Prereleases and newer stable releases | `brew install --cask weihyo/tap/ropy@prerelease` | `brew upgrade --cask ropy@prerelease` |

Both channels install `Ropy.app`. Current macOS releases are unsigned and not notarized. See the [macOS installation guide](docs/macos-installation.md) for manual DMG installation and switching channels.

### Windows

Install with [Scoop](https://scoop.sh/) (`scoop update ropy` to update):

```powershell
scoop bucket add extras
scoop install ropy
```

### Linux

- **Arch Linux (`x86_64`)**: Install [`ropy-bin`](https://aur.archlinux.org/packages/ropy-bin) for stable releases or [`ropy-prerelease-bin`](https://aur.archlinux.org/packages/ropy-prerelease-bin) to include prereleases. See the [Arch installation guide](packaging/aur/README.md#install-from-aur).
- **Other distributions**: Download a pre-built binary from [Releases](https://github.com/weihyo/ropy/releases) or [build from source](docs/development.md).

Ropy supports X11 and native Wayland. Background clipboard capture and immediate paste on Wayland depend on compositor support; see the [Wayland guide](docs/wayland.md) for setup and compatibility.

## Usage

Ropy starts hidden in the system tray. Open it with your global hotkey, the tray icon, or `ropy --show` on Linux. By default, Ropy keeps 200 ordinary records; pinned and favorited records are excluded from the [retention limit](docs/configuration.md#history-retention).

1. Press `/` to search.
2. Press `Enter` to leave the search field, then `Up`/`Down` or `J`/`K` to select a record. Hold `Space` to preview it.
3. Press `Enter` to copy or paste immediately, depending on your confirmation mode.

To combine several text items, Ctrl-click the first one (Command-click on macOS), then click the others in the order you want. You can also press `M` on each item. Press `Enter` to copy or paste the selection as plain text with a line break between items.

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/images/main/ropy/search-preview.png" alt="Search results for “review” with the full meeting agenda open beside the selected note" width="80%">
</p>

Change the confirmation mode in Settings. For all shortcuts, open **Help** in Ropy or see the [shortcut guide](docs/keybindings.md).

## Documentation

- **User guides**: [Configuration](docs/configuration.md) · [Shortcuts](docs/keybindings.md) · [Themes](docs/themes.md) · [Wayland](docs/wayland.md)
- **Development**: [Build and test](docs/development.md) · [Contributing](CONTRIBUTING.md) · [Full documentation index](docs/README.md)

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
