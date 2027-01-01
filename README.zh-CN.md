<p align="center"><img src="assets/logo.svg" alt="Ropy Logo" width="20%"></p>

<h2 align="center"><em><strong>R</strong>opy <strong>O</strong>rganizes <strong>P</strong>revious <strong>Y</strong>anks</em></h2>

<p align="center">
<a href="https://github.com/weihyo/ropy/releases"><img src="https://img.shields.io/github/v/release/weihyo/ropy" alt="Release"></a>
<a href="https://github.com/weihyo/ropy/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
<a href="https://github.com/weihyo/ropy"><img src="https://img.shields.io/github/stars/weihyo/ropy" alt="Stars"></a>
</p>

<p align="center">使用 Rust 和 GPUI 编写的跨平台原生剪贴板管理器。</p>

<p align="center"><a href="https://ropy.weihyo.dev/">官网</a> | <a href="README.md">English</a> | 简体中文</p>

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/images/main/ropy/hero.png" alt="Ropy 剪贴板历史的浅色列表和深色网格视图" width="80%">
</p>

## 特性

- [选择要记录的格式](docs/configuration.md#clipboard-formats)：纯文本、富文本、图片和文件路径。记录自动去重。
- 列表与网格布局，支持全历史搜索和筛选。
- 预览、置顶和收藏记录。
- 原生支持 macOS、Windows 和 Linux，集成系统托盘。
- 自定义快捷键、主题、语言、开机自启和确认模式。

## 安装

从 [Releases](https://github.com/weihyo/ropy/releases) 下载预编译包，或通过以下包管理器安装。通过包管理器安装的版本由对应包管理器升级，应用内仍可检查更新。

### macOS

macOS 预编译包和 Homebrew Cask 仅支持 Apple Silicon（`arm64`）；Intel Mac 可[从源码构建](docs/development.md)。从自建 [Homebrew tap](https://github.com/weihyo/homebrew-tap) 选择一个渠道：

| 渠道 | 安装 | 升级 |
| --- | --- | --- |
| 稳定版 | `brew install --cask weihyo/tap/ropy` | `brew upgrade --cask ropy` |
| 预发布版和更新的稳定版 | `brew install --cask weihyo/tap/ropy@prerelease` | `brew upgrade --cask ropy@prerelease` |

两个渠道均安装 `Ropy.app`。当前 macOS 发布尚未签名和公证。手动安装 DMG 和切换渠道见 [macOS 安装指南](docs/macos-installation.md)。

### Windows

使用 [Scoop](https://scoop.sh/) 安装（运行 `scoop update ropy` 升级）：

```powershell
scoop bucket add extras
scoop install ropy
```

### Linux

- **Arch Linux（`x86_64`）**：从 AUR 安装稳定版 [`ropy-bin`](https://aur.archlinux.org/packages/ropy-bin)，或安装 [`ropy-prerelease-bin`](https://aur.archlinux.org/packages/ropy-prerelease-bin) 同时接收预发布版。见 [Arch 安装说明](packaging/aur/README.md#install-from-aur)。
- **其他发行版**：从 [Releases](https://github.com/weihyo/ropy/releases) 下载预编译包，或[从源码构建](docs/development.md)。

Ropy 支持 X11 与原生 Wayland。Wayland 下的后台剪贴板捕获和自动粘贴取决于合成器支持，配置方式和兼容性见 [Wayland 指南](docs/wayland.md)。

## 使用

Ropy 启动后隐藏在系统托盘中。使用全局快捷键、托盘图标或 Linux 下的 `ropy --show` 打开窗口。默认保留 200 条普通记录，置顶和收藏的记录不计入[存储上限](docs/configuration.md#history-retention)。

1. 按 `/` 搜索。
2. 按 `Enter` 退出搜索框，再用 `Up`/`Down` 或 `J`/`K` 选择记录；按住 `Space` 预览。
3. 按 `Enter` 复制或立即粘贴，取决于确认模式。

要合并多条文本，按住 `Ctrl`（macOS 上用 `⌘`）点击第一条，再依次点击其他记录。也可以用方向键移动，按 `M` 勾选。按下 `Enter` 后，Ropy 会按勾选顺序复制或粘贴纯文本，记录之间用换行分隔。

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/images/main/ropy/search-preview.png" alt="搜索“review”后，选中笔记的右侧显示完整会议议程" width="80%">
</p>

在设置中切换确认模式。完整快捷键见应用内 **帮助** 或[快捷键指南](docs/keybindings.md)。

## 文档

- **用户指南**：[配置](docs/configuration.md) · [快捷键](docs/keybindings.md) · [主题](docs/themes.md) · [Wayland](docs/wayland.md)
- **开发指南**：[构建与测试](docs/development.md) · [贡献指南](CONTRIBUTING.zh-CN.md) · [完整文档目录](docs/README.md)

## 局限性与范围

- 不记录来源应用：系统剪贴板不会暴露复制条目的原始应用程序。
- 无插件或扩展系统计划：Ropy 专注于简洁和小体积。
- 暂不支持云同步。
- 以 GUI 为主，不提供完整的命令行历史管理（Linux 下的 `ropy --show` 用于打开窗口）。

## 致谢

- 灵感来自 Ditto、Maccy 和 CopyQ 等剪贴板管理器。
- 感谢 Rust 社区及 Ropy 使用的上游项目：[GPUI Kit](https://github.com/longbridge/gpui-kit)、[clipkit](https://github.com/weihyo/clipkit)、[redb](https://github.com/cberner/redb) 等。

## Star 历史

<a href="https://www.star-history.com/?repos=weihyo%2Fropy&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=weihyo/ropy&type=date&legend=top-left" />
 </picture>
</a>
