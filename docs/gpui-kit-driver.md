# Interactive demo and GPUI Kit Driver

Use the interactive demo to exercise the production history popup, settings and preview with synthetic data. For manual use, build with `demo`. For automation, the opt-in [`driver` feature](../Cargo.toml) enables both the demo and [GPUI Kit Driver 1.1.0](https://github.com/longbridge/gpui-kit/blob/v1.1.0/website/docs/driver.md). Ropy requires debug assertions for both modes and does not enable Kit's `driver-in-release` feature.

**Do not pass `--demo` to an older binary.** [Ropy 0.7.5](https://github.com/weihyo/ropy/blob/40aac08bff4e65b8ce0883b50e68bc4bd8100fbf/src/main.rs) can ignore it and start normally with the user's real history. Use the Cargo commands below from this checkout. Keep `GPUI_KIT_DRIVER` unset in your shell. The native test sets it only for the isolated child.

## Run the demo

Complete the [development prerequisites](development.md#prerequisites). The demo needs a graphical desktop. For native validation, use an [isolated session](../.agents/skills/cross-platform-gui-e2e-test/SKILL.md). The demo isolates Ropy's data and application actions, not the desktop itself.

```sh
cargo run --locked --features demo -- --demo
cargo run --locked --features demo -- --demo --theme ropy-dark --locale zh-CN --layout grid --reduce-motion
```

The popup starts visible, active and pinned. It contains five records, including pinned text, a code sample, favorite rich text, an image and a file list.

1. Press `/`, type `println`, then press Enter to focus the matching record. Hold Space to preview it. Release Space to close the preview.
2. Favorite or delete a record. Change a setting. Each history mutation refreshes the list from the temporary database.
3. Press Escape to leave a dialog, settings or search. When Escape would dismiss the main popup, the demo exits. Closing the main window also exits. There is no tray or global shortcut to reopen it.
4. Run the command again. The original records and settings return.

| Option | Behavior |
| --- | --- |
| `--theme ID` | Select a [bundled theme](themes.md). Default: `ropy-light`. |
| `--locale CODE` | Choose `en` (default), `zh-CN` or `ja`. |
| `--layout MODE` | Choose `list` (default) or `grid`. |
| `--reduce-motion` | Request reduced motion for this run. |
| `--fail-copy` | Simulate a failed history copy. The board reports the failure and keeps the previous clipboard contents. |
| `--smoke` | Print `demo-ready` and exit after the first populated frame and thumbnail have rendered. Require both the marker and exit status 0. |

[Startup](../src/main.rs) handles demo requests before updater recovery, normal logging and single-instance activation. Missing build support, invalid options and setup failures stop the launch. A ten-second deadline covers window opening, the initial history refresh and thumbnail rendering. If the smoke check fails, inspect stderr and verify the desktop is available. Do not retry without `--demo`.

## What is isolated

The [demo runtime](../src/demo/runtime.rs) creates a temporary profile for each launch. It seeds a real [repository](../crates/ropy-core/src/repository/repo.rs) with fixed local timestamps and stores the database, payloads, referenced files, configuration and edited themes under that directory. The initial catalog contains only bundled themes. GPUI shutdown closes the repository and removes the profile. A forced process termination can leave a temporary directory behind.

| Operation | Demo behavior |
| --- | --- |
| Capture, global shortcuts and tray | No native services. Application shortcuts still work. |
| History copy and immediate paste | The [copy handler](../src/gui/board/clipboard_ops.rs) waits for the simulated writer's reply. Text and rich text use plain text; images and file lists use paths. Success never hides the popup or sends a paste shortcut to another app, even when unpinned. |
| Component cut, copy and paste | The [GPUI platform adapter](../src/demo/platform.rs) keeps the clipboard in memory. Linux primary selection and the macOS find pasteboard are disabled. |
| Autostart and updates | Preferences affect only the temporary configuration. No OS registration, scheduled or manual update requests, installation or restart. |
| External actions | No links, folder launches, native file prompts, theme exports or access to Ropy's normal log directory. |

The [promotional modes](promo-screenshots.md) still shield the main controls; only `--promo-preview` permits limited preview interaction. The [memory benchmark](../src/benchmark.rs) keeps its hidden window and separate readiness contract.

## Verify the UI

```sh
cargo test --locked -p ropy --features demo demo::
cargo run --locked --features demo -- --demo --smoke --reduce-motion
```

The first command uses the test platform and disposable storage. The second opens a native window; it checks startup and rendering, not interaction or native isolation.

The [main popup](../src/gui/app.rs), [preview](../src/gui/board/preview_window.rs) and [promotional window](../src/promo.rs) use `gpui_kit::open_window`. Kit installs one `Root`. Normal startup remains hidden by default. The [popup owner](../src/gui/window.rs) reuses the board across Wayland window recreation, reattaches window-bound controls and queues concurrent requests behind one open.

Use these targets in [GPUI integration tests](testing.md) and Driver queries:

- Wait for `demo-ready`, then use `history-search`, `settings-button` and `filter-text-btn` rather than translated labels or screen positions.
- Find a card by `("record", id)` and check its selected state. Use the record ID from the current snapshot, not a list index. File-list IDs can change between runs because the referenced paths are temporary.
- After a search or mutation, wait for the expected result. For preview, target the other window and wait for `("preview-record", id)`. Check `preview-load-error` and bound the wait. A frame or an existing preview window does not prove that the selected image has loaded.

Before claiming native isolation, repeat the following on each [disposable desktop](release-acceptance.md). Record the build, OS, display backend and results separately.

1. Put a unique marker in the desktop clipboard and a distinct theme in the test user's profile. Verify the theme is absent, the marker never enters the demo and native clipboard instrumentation reports zero reads and writes.
2. Exercise copy success, `--fail-copy`, immediate paste and input shortcuts. Verify that the clipboard is unchanged and no paste reaches another application.
3. Change autostart and update preferences. Check that no registration, network request or user file changes. Close the demo and verify cleanup. Force a setup failure and verify normal startup never runs.
4. Repeat in two languages and both layouts. Verify dialog focus, preview dismissal and the separate promotional and benchmark contracts.

## Run the Driver checks

For external control, [startup](../src/demo.rs) accepts only `GPUI_KIT_DRIVER=stdin` in a debug build with `--features driver` and either `--demo` or `--promo-preview`. Normal startup, distribution builds, socket transports, `--promo`, the memory benchmark and `--demo --smoke` reject external Driver requests. The smoke marker would mix plain text with JSON replies. Never forward stdin to a network client. Driver commands can send input and write files as the current user.

Run the [protocol checks](../src/demo/driver/smoke.rs) without a desktop:

```sh
cargo test --locked -p ropy --features driver test_driver_
```

These tests run commands through Kit's `Session` on the test platform. They register test windows explicitly. Only the [native check](../tests/gpui_driver.rs) tests stdin, automatic window registration and shutdown on EOF.

For the [README hero](promo-screenshots.md), run `./scripts/capture-promo.sh` on macOS with `GPUI_KIT_DRIVER` unset. Each `--promo --screenshot` child uses its own `Session` and a Metal-backed `HeadlessAppContext`. The script combines a light list and a dark grid (`--grid`) into a single English image by default. Neither layout accepts external commands or needs a separate desktop.

On a dedicated test desktop, set `ROPY_DRIVER_OUTPUT` to a directory for evidence. On macOS, use a [separate test account and graphical session](../.agents/skills/cross-platform-gui-e2e-test/references/macos.md). Do not use the everyday account.

```sh
ROPY_DRIVER_OUTPUT=target/driver cargo test --locked -p ropy --features driver --test gpui_driver -- --ignored
```

The test runs the binary built by Cargo four times:

- `--promo-preview`: select the code sample through the promotional input shield.
- `--demo`: open Help, the shortcut editor, About and Settings. Apply Ropy Dark, switch from list to grid, turn Space preview off and back on, and enter `999999` as the storage limit. Verify that the invalid value stays focused with Save disabled. Replace it with `80` and press Enter to save it directly. Check that enabling case-sensitive search removes the match for `PRINTLN` and that `println` selects exactly one card.
- `--demo --demo-paging` with `--layout list` and `--layout grid`: start with 235 records and a storage limit of 500. Drag the scrollbar to row 100, scroll to row 235 and reopen the popup. Repeat the drag and reopen. Each time, require a new window ID and the original first selection.

The first two runs verify preview text in a second window, release Space and check that the original window and selection remain. The paging fixtures use the Driver-only `key ropy_reopen` command to close and recreate a transient window over the retained board. They do not test hiding a resident window or activating it through a system hotkey.

Each test creates a fresh `driver-*` directory with a `session.jsonl` transcript under each of `promo/`, `demo/`, `history-list/` and `history-grid/`. On macOS the first two directories also contain `main.png` and `preview.png`, and `demo/` contains `invalid-limit.png`. Both history directories include `history-tail.png` and `history-reopened.png`. If the test fails, check stderr and the last command and reply. The runner limits each child to 30 seconds and stops only that child. Do not retry against a normal profile.

### Native support and verification

The table describes backend capabilities, not release acceptance results.

| Platform | Input and queries | Screenshot and recording | Background activation policy |
| --- | --- | --- | --- |
| macOS | Yes | Metal | Kit prevents activation by default. |
| Linux X11 and Wayland | Yes | Not supported by the locked native backend | The window can take focus. |
| Windows | Yes | [Direct3D 11](https://docs.rs/crate/gpui_platform_windows/0.3.0/source/src/window.rs#1073) (not verified on a native desktop) | The window can take focus. |

The upstream guide lists WGPU capture on Linux, but the locked [X11](https://docs.rs/crate/gpui_platform_linux/0.3.0/source/src/linux/x11/window.rs) and [Wayland](https://docs.rs/crate/gpui_platform_linux/0.3.0/source/src/linux/wayland/window.rs) windows inherit the [unsupported `render_to_image` default](https://docs.rs/crate/gpui/0.3.0/source/src/platform.rs). Use the isolated desktop's capture tools for Linux screenshots. A failed Driver command also makes the child exit with a failure status.

The 1.0.0 integration check on 2026-12-14 passed the original promo and demo fixtures on Ubuntu 26.04.1 ARM64 with software rendering, once under Xvfb and Openbox 3.6.1 and once under Sway 1.11 with XWayland disabled. Screenshots came from the isolated desktops, not Driver. The check used a development build and did not cover native macOS or Windows.

Record the build, OS, architecture and display backend with each result. These checks do not replace [native acceptance](release-acceptance.md) for real clipboard, paste, global shortcuts, tray or compositor behavior.

## Write a Driver script

On the same isolated desktop, start a session from this checkout. Set the transport for this command only:

```sh
GPUI_KIT_DRIVER=stdin cargo run --locked -p ropy --bin ropy --features driver -- --demo --reduce-motion
```

Use the [locked protocol](https://github.com/longbridge/gpui-kit/blob/v1.1.0/website/docs/driver.md). Send one line at a time and require a JSON reply with `ok: true` before sending the next command. Check `count`, `visible` and the resulting state, not just the input acknowledgement. Bound all waits.

- Use `windows` and `target <id>` rather than window titles. For the demo, wait for `find id:demo-ready` before clicking controls.
- Use `find id:theme-select` and `find id:layout-select` to check the current choices. Scroll `id:settings-content` to reach `max-storage-input`. Check `disabled` on `max-storage-save-button`. After a successful save, the edit buffer is empty and the saved value becomes the placeholder. Driver does not return placeholders. Verify the saved setting in the [headless fixture](../src/demo/runtime/tests.rs).
- After filtering, use `find role:listitem within=demo-ready`. Read the selected element's last path component, `record-<id>`, and verify `find id:preview-record-<id>` in the preview.
- Kit's `key space` sends a complete press. The [isolated Driver session](../src/demo/driver.rs) also accepts `key ropy_space_down` and `key ropy_space_up` to hold Space across commands. Target the main popup again before release. These keys are not registered during manual use.
- Close stdin and require a successful child exit. Keep any capture paths inside the disposable session.
