<p align="center"><img src="assets/logo.svg" alt="Ropy Logo" width="20%"></p>

<h2 align="center"><em><strong>R</strong>opy <strong>O</strong>rganizes <strong>P</strong>revious <strong>Y</strong>anks</em></h2>

<p align="center">
<a href="https://github.com/weihyo/ropy/releases"><img src="https://img.shields.io/github/v/release/weihyo/ropy" alt="Release"></a>
<a href="https://github.com/weihyo/ropy/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
<a href="https://github.com/weihyo/ropy"><img src="https://img.shields.io/github/stars/weihyo/ropy" alt="Stars"></a>
</p>

<p align="center">使用 Rust 和 GPUI 编写的跨平台原生剪贴板管理器。</p>

<p align="center"><a href="README.md">English</a> | 简体中文</p>

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/ropy-images/main/screenshots/2026-12-15/ropy-hero.png" alt="Ropy 剪贴板历史的浅色列表和深色网格视图" width="80%">
</p>

## 特性

- 追踪文本、富文本（HTML/RTF）、图片和文件路径历史，并基于内容去重。
- 支持列表和网格布局切换，以及覆盖全部已保存记录的搜索（支持区分大小写、全词匹配和内容类型筛选）。
- 悬浮或按住 `Space` 预览文本和图片；置顶或收藏的记录不会被自动清理。
- 支持 macOS、Windows 和 Linux（X11 与原生 [Wayland](docs/wayland.md)，能力取决于合成器支持），提供系统托盘集成和应用内更新。
- 可配置全局快捷键、列表快捷键、自定义主题、语言、开机自启和确认模式。

## 安装

从 [Releases](https://github.com/weihyo/ropy/releases) 下载预编译包，或通过以下包管理器安装。

### macOS

从自建 [Homebrew tap](https://github.com/weihyo/homebrew-tap) 选择一个渠道：

| 渠道 | 安装 | 升级 |
| --- | --- | --- |
| 稳定版 | `brew install --cask weihyo/tap/ropy` | `brew upgrade --cask ropy` |
| 预发布版和更新的稳定版 | `brew install --cask weihyo/tap/ropy@prerelease` | `brew upgrade --cask ropy@prerelease` |

两个渠道都安装 `Ropy.app`，不能同时安装。切换时，先退出 Ropy，按当前渠道运行 `brew uninstall --cask ropy` 或 `brew uninstall --cask ropy@prerelease`，再安装另一个渠道。卸载会保留历史记录和设置。

> [!NOTE]
> 当前发布尚未签名和公证。Homebrew Cask 会自动移除 `com.apple.quarantine`。手动安装 DMG 时，请确认下载来源可信，将 `Ropy.app` 拖到应用程序文件夹，并在 **系统设置 → 隐私与安全性** 中允许运行，或执行以下命令（提示权限不足时加 `sudo`）：
>
> ```sh
> xattr -r -d com.apple.quarantine /Applications/Ropy.app
> ```

### Windows

使用 [Scoop](https://scoop.sh/) 安装（运行 `scoop update ropy` 升级）：

```powershell
scoop bucket add extras
scoop install ropy
```

### Linux（X11 与 Wayland）

- **Arch Linux（`x86_64`）**：从 AUR 安装稳定版 [`ropy-bin`](https://aur.archlinux.org/packages/ropy-bin)，或安装 `ropy-prerelease-bin` 同时接收预发布版。命令见 [Arch 安装说明](packaging/aur/README.md#install-from-aur)。
- **Wayland**：当前源码支持原生 Wayland 窗口，无需 XWayland 或 `DISPLAY`（通过 `ropy --show` 打开；预编译包以对应发布说明为准）。剪贴板捕获和自动粘贴依赖合成器协议；已完成原生 Sway 实测，GNOME、KDE 和 Niri 尚未逐一验证。唤起方式、浮动窗口规则和能力限制见 [Wayland 指南](docs/wayland.md)。

通过包管理器安装的版本由对应包管理器升级，应用内仍可检查更新。从源码构建见[开发指南](docs/development.md)（源码构建反映当前工作区，而非特定预编译版本）。

## 使用

Ropy 启动后隐藏在系统托盘中并开始记录历史（默认保留 200 条普通记录，置顶和收藏的记录不计入[存储上限](docs/configuration.md#history-retention)）。使用全局快捷键、托盘图标或 Linux 下的 `ropy --show` 打开窗口，向下滚动会自动加载更早的记录。

1. 按 `/` 搜索全部已保存记录，可切换区分大小写、全词匹配或按内容类型筛选。
2. 在搜索框中按 `Enter` 返回结果列表并保留当前条件，用 `Up`/`Down` 或 `J`/`K` 选择记录（网格模式下用 `H`/`L` 切换列）。
3. 按住 `Space` 预览选中的记录，松开关闭。
4. 按 `Enter` 或 `1`–`5` 确认，按 `Shift+Enter` 以纯文本粘贴富文本记录。

<p align="center">
<img src="https://raw.githubusercontent.com/weihyo/ropy-images/main/screenshots/2026-12-15/ropy-search-preview.png" alt="搜索“review”后，选中笔记的右侧显示完整会议议程" width="80%">
</p>

可在设置中切换复制到剪贴板或立即粘贴。完整快捷键与自定义方式见应用内 **帮助** 或[快捷键指南](docs/keybindings.md)，创建和编辑配色见[自定义主题](docs/themes.md)。

## 文档

- [配置与恢复](docs/configuration.md)：配置文件路径、确认模式、存储上限与加载错误恢复
- [快捷键指南](docs/keybindings.md)：完整键位、自定义方法与冲突处理
- [自定义主题](docs/themes.md)：个人配色文件、应用内编辑与重载回退
- [原生 Wayland 支持](docs/wayland.md)：唤起方式、浮动规则与合成器能力限制
- [开发指南](docs/development.md)与[贡献指南](CONTRIBUTING.zh-CN.md)：从源码构建、测试与 PR 流程
- [文档索引](docs/README.md)：架构说明、发布验收与基准数据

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
