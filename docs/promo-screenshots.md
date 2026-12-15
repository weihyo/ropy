# Promotional screenshots

Use [GPUI Kit Driver](gpui-kit-driver.md) to render the README hero from the production board on macOS. Capture runs offscreen. It does not open a desktop window or replace [native GUI tests](testing.md#promotional-captures).

## Prerequisites

Use a Mac with Metal, Python 3 and the [development toolchain](development.md#prerequisites). Leave `GPUI_KIT_DRIVER` unset. The script runs Driver commands inside Ropy, without stdin or sockets. It does not use macOS Screen Recording or Accessibility APIs to capture the board.

## Capture

From the repository root, run:

```sh
./scripts/capture-promo.sh
```

The script builds Ropy with `--features driver` and prints the path to `target/promo/ropy-hero.png`. This 1760×1320 image shows a Ropy Light list behind a Ropy Dark grid on a mint and sand background. Both windows use English by default.

A successful run replaces only `ropy-hero.png` in the output directory. The two source captures are temporary. To reuse a debug build or choose a different output directory, run:

```sh
cargo build --locked -p ropy --bin ropy --features driver
./scripts/capture-promo.sh --binary target/debug/ropy --output /tmp/ropy-promo
```

Use `--binary` only with a build from this checkout that has debug assertions and the `driver` feature. Do not use an installed release. For a localized preview, pass `--language zh-CN` or `--language ja` with a different `--output` directory to keep the English hero.

## Isolation and output contract

Each child starts before normal logging and application startup. It uses [fixed records](../src/promo.rs), a fixed local date, localized content and a temporary directory for the bundled logo, configuration and repository. It does not read personal history or settings, access the system clipboard, register hotkeys or start the tray, autostart or update services.

The [offscreen capture](../src/promo/screenshot.rs) uses GPUI's test platform with macOS text shaping and the Metal renderer. Driver checks the requested layout and visible records before saving each 400×550 board at 2×. Blank frames and sizes other than 800×1100 fail the capture. Ropy applies a 16-point corner mask because the window server does not draw the offscreen frame.

- **List:** four records show the app name, description, code and logo. Driver waits for the board to request and load the logo.
- **Grid:** eight different records include a pinned repository link, a command, two color swatches, a favorite preview tip, a file group and two notes. The grid fills the foreground window without repeating the list.

The [hero compositor](../src/promo/hero.rs) scales the two captures, adds shadows and overlaps the windows without covering the list text. Fonts and rasterization can vary between Macs, so compare content and layout rather than hashes across machines.

## Preview interaction probe

Unlike the screenshot command, this probe opens a native window. Use an [isolated desktop](../.agents/skills/cross-platform-gui-e2e-test/SKILL.md). Build with `cargo build --locked`, then run `target/debug/ropy --promo-preview ropy-light en /tmp/ropy-preview-ready`. The ready file must have an existing parent directory. This mode uses disposable storage and demo records, including a 1,000-line text record. Use Up/Down to select a record, hold Space to preview, and release Space or press Escape to close. Image previews support wheel zoom, left-button drag, Fit and Original size. Main-window buttons and all non-preview commands remain shielded. Stop this process with Ctrl+C when finished.

This probe verifies native preview rendering and focus only; it does not replace isolated-account clipboard/hotkey E2E testing. The ordinary `--promo` mode remains noninteractive.

## Failure diagnosis and internal entry points

If rendering or composition fails, check the reported `capture-*.log` for the command and error. Verify the build features and Metal availability. Each child has a 30-second timeout. A failure leaves the previous hero intact and removes the temporary captures and profiles.

To isolate a rendering problem, use the same Driver build from the repository root:

```sh
target/debug/ropy --promo --screenshot ropy-light en /tmp/ropy-light.png
target/debug/ropy --promo --screenshot --grid ropy-dark en /tmp/ropy-dark-grid.png
target/debug/ropy --compose-promo --hero /tmp/ropy-hero.png /tmp/ropy-light.png /tmp/ropy-dark-grid.png
```

For native inspection on an isolated desktop, `target/debug/ropy --promo ropy-light en /tmp/ropy-ready` writes its PID to the ready file after rendering. The parent directory must exist. Stop the process with Ctrl+C.
