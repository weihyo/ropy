# Interactive demo and GPUI Kit Driver

Use the interactive demo to exercise the production history popup, settings and preview with synthetic data. It requires a debug build with the `demo` feature. The four preparation stages for [Issue #414](https://github.com/weihyo/ropy/issues/414) are implemented in this checkout. [GPUI Kit Driver](https://github.com/longbridge/gpui-kit/blob/62ffee8bb8d45c7f47e2283d8f6477a30bf58497/website/docs/driver.md) is not integrated: the [locked](../Cargo.lock) `gpui-kit` 0.13.0 release has no `driver` feature.

**Do not pass `--demo` to an older binary.** [Ropy 0.7.5](https://github.com/weihyo/ropy/blob/40aac08bff4e65b8ce0883b50e68bc4bd8100fbf/src/main.rs) can ignore it and start normally with the user's real history. Use the Cargo commands below from this checkout. Keep `GPUI_KIT_DRIVER` unset.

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

Use these targets in [GPUI integration tests](testing.md). They do not expose a driver endpoint.

- Wait for `demo-ready`, then use `history-search`, `settings-button` and `filter-text-btn` rather than translated labels or screen positions.
- Find a card by `("record", id)` and check its selected state. Use the record ID from the current snapshot, not a list index. File-list IDs can change between runs because the referenced paths are temporary.
- After a search or mutation, wait for the expected result. For preview, target the other window and wait for `("preview-record", id)`. Check `preview-load-error` and bound the wait. A frame or an existing preview window does not prove that the selected image has loaded.

Before claiming native isolation, repeat the following on each [disposable desktop](release-acceptance.md). Record the build, OS, display backend and results separately.

1. Put a unique marker in the desktop clipboard and a distinct theme in the test user's profile. Verify the theme is absent, the marker never enters the demo and native clipboard instrumentation reports zero reads and writes.
2. Exercise copy success, `--fail-copy`, immediate paste and input shortcuts. Verify that the clipboard is unchanged and no paste reaches another application.
3. Change autostart and update preferences. Check that no registration, network request or user file changes. Close the demo and verify cleanup. Force a setup failure and verify normal startup never runs.
4. Repeat in two languages and both layouts. Verify dialog focus, preview dismissal and the separate promotional and benchmark contracts.

## Driver integration still pending

Recheck the protocol and the [Ropy GPUI upgrade notes](../.agents/skills/ropy-gpui/SKILL.md) when a compatible Kit release is published. Do not use a floating upstream branch. The current build rejects `GPUI_KIT_DRIVER`. A future opt-in `driver` feature should forward to `gpui-kit/driver` only for debug use, outside default and distribution builds. Allow only `stdin` in explicitly isolated modes. Never expose the driver remotely.

Start with a `--promo-preview` smoke test: list windows, identify the promotional window and verify a preview interaction. Then exercise `--demo` with synthetic records. Check JSON replies for the window, match count and resulting state. Record macOS, X11, Wayland and Windows evidence separately, with captures where supported. Keep [native acceptance](release-acceptance.md) for real clipboard, paste, global shortcuts, tray and compositor behavior.
