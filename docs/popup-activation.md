# Faster activation of the history popup

**Status (2026-12-19):** Implemented shared changes 1–3, opt-in activation instrumentation, Hyprland rule caching and cancellable focus fallback, and unit-tested X11/Windows guards on top of `8914140` / `d4e46f3` ([#461](https://github.com/weihyo/ropy/issues/461), [#467](https://github.com/weihyo/ropy/issues/467)). Isolated Release measurements below cover native Wayland on Hyprland `0.57.2` (with headless Sway `1.12` smoke verification); Windows, macOS and native X11 remain untested locally. The targets below are design targets, not release gates.

A user presses the global shortcut and immediately selects a record. Optimize the time until the correct history is visible **and** the popup accepts keyboard input. Keep one board and the existing [window lifetimes](../src/gui/window.rs): reuse the native window on Windows, macOS and X11; recreate it on native Wayland. Measure the cost of recreation before changing GPUI.

## What counts as ready?

A warm activation starts with Ropy running, the unpinned popup hidden after a previous use, and a native editor focused. Use a working, registered shortcut. Report registration failures separately. Do not mix first activation, pinned refocus, tray actions or Linux `--show` with this sample.

| Proposed warm target | P50 | P95 |
| --- | ---: | ---: |
| Windows, macOS and X11, unchanged history (reported separately) | ≤ 25 ms | ≤ 50 ms |
| Native Wayland, unchanged history (per compositor) | ≤ 33 ms | ≤ 50 ms |
| New capture while hidden (cache miss, per backend) | +1 first-page read | ≤ 65 ms |

Start the test clock when the final key of the shortcut goes down. Measure two intervals from that event on the same host monotonic clock (`CLOCK_MONOTONIC`, `QueryPerformanceCounter` or `mach_continuous_time`):

- **Content visible:** the first presented frame showing the expected selection and current records, or the correct empty state. When desktop open animations are active, count the first composited frame with non-zero popup opacity and report animation completion separately. A blank shell, spinner or stale list does not count.
- **Keyboard ready:** the popup has native focus and handles normal input. Verify with an arrow key that moves the selection, or `/` to focus search on an empty list. Never force focus or send keys directly to the window.

Use the later of the two times **per attempt**, then calculate percentiles. Do not subtract timestamps from unrelated clocks.

External 60 Hz screen capture (`16.7 ms` refresh plus capture phase) and blind key polling into a live editor cannot resolve a 25 to 33 ms budget without aliasing or corrupting editor state. Measure readiness with a two-part harness instead:

- **Focus and input probe:** focus a minimal harness-owned native target window that records `t_inject` when injecting the final shortcut key and logs any keystrokes it receives. Wait for native focus handoff (`FocusOut` or `wl_keyboard::leave` on the target window), immediately inject one probe key through the desktop input stack, and record the monotonic timestamp when Ropy handles the resulting board action. Separately run fixed-deadline type-ahead checks that inject the selection key at the target budget after `t_inject` to confirm early user keystrokes are not dropped or leaked to the target window.
- **Presentation timestamp:** pair opt-in Ropy milestones with native presentation feedback where supported (`wp_presentation_feedback` or the first post-content `wl_surface.frame` callback on Wayland, DXGI or Metal present completion on Windows and macOS). Use external high-frame-rate capture only as a cross-check, recording its capture cadence and compositor overhead. A map event, a CPU-only GPUI `Window::draw` or an unpresented command buffer alone cannot prove visibility.

## Activation path and instrumentation

[Shortcut handling](../src/gui/hotkey.rs) delegates to [popup activation](../src/gui/window.rs). The shortcut toggles a focused, active popup; an unfocused pinned popup comes forward. A tray request shows the requested panel rather than toggling it. Concurrent opens share one pending window.

Opt-in timing lives in [activation tracing](../src/gui/activation_trace.rs) and the Linux Wayland [presentation tracker](../src/linux/presentation.rs). Set `ROPY_TRACE_ACTIVATION=1` to emit JSONL milestones to `target: "ropy::activation"` in the daily rolling log. Events correlate by `activation_id` on the host monotonic clock and record shortcut receipt, UI dispatch, rule preparation, window creation or reuse, board attachment, history readiness, first frame tick, content draw/paint, `wl_surface.frame` / `wp_presentation` feedback, focus completion and first handled board action. Tracing stays inert when the variable is unset or falsy, and never logs clipboard content, search queries or activation tokens.

## Implemented shared changes

1. **Reuse a valid first page (implemented).** [History state](../src/gui/board/history.rs) separates repository backing (`HistoryBacking::Stored`) from `version` and records an explicit `FirstPage` descriptor (`version`, [HistoryQuery](../crates/ropy-core/src/repository/history.rs), retained row count and iteration-zero continuation cursor). `suspend_history` retains only `0..first_page.len` and restores `next` from `first_page.next` when `cached.start == 0`, discarding deeper pages and clearing stale rows when evicted past page zero. `resume_history` reuses the cached first page with zero database reads when `history_version`, `HistoryQuery` and `FirstPage` match (including validated empty databases) and no mutation or retention refresh is pending. While `!activated`, [capture notifications](../src/app.rs), [board refresh](../src/gui/board/record_ops.rs) and empty `clear_search` calls skip redundant `cx.notify()` redraws.
2. **Keep paging correct without extra state machines (implemented).** [Page::run](../src/gui/board/history.rs) captures the exact `Option<HistoryCursor>` after iteration zero. On a version or query mismatch, stale rows are cleared before display or confirmation and read afresh. [Read cancellation and write ownership](architecture.md#history-paging-and-retention) remain unchanged, and [confirmation](../src/gui/board/clipboard_ops.rs) still loads the original record by ID and waits for clipboard acknowledgement.
3. **Prepare the requested panel before drawing and overlap cache-miss reads (implemented).** [window.rs](../src/gui/window.rs) and [tray.rs](../src/gui/tray.rs) coalesce concurrent requests through structured `OpenIntent` / `OpenPolicy` values instead of opaque closures. Before `reopen_window`, `prepare_for_transient_open` sets the requested panel, starts any cache-miss history read in the background, and sets `TransientRenderState::DeferInitialDraw` so GPUI's pre-configure throwaway `Window::draw` inside `App::open_window_sync` does not lay out and paint the board twice before `xdg_surface.configure`. Once the window opens, `finish_transient_open` clears the deferred draw flag, drains any already-completed background read non-blockingly (`poll_ready_history_read`) before frame 1 paints, and rolls back through `suspend_history()` if reopening fails.
4. **Lazy `SettingsEditor::new` deferral (skipped after measurement).** Baseline and candidate profiling measured `SettingsEditor::new` at `53.5–70.0 µs` P50 (`< 0.2%` of activation time), so lazy widget deferral was intentionally skipped.

## Platform experiments and status

| Backend | Status | Summary and verification |
| --- | --- | --- |
| Native Wayland (Hyprland) | Implemented & measured | Cached [PopupRules::prepare](../src/linux/hyprland.rs) across warm opens while the `.socket2.sock` [hotkey listener](../src/gui/hotkey/hyprland.rs) watches `configreloaded>>` (0.0 µs warm P50 vs ~200 µs IPC). Replaced the detached 20 ms `j/clients` polling loop with generation-owned `PendingHyprlandFocus` in [window.rs](../src/gui/window.rs), cancelling synchronously on `wl_keyboard::enter` or dismissal while keeping immediate focus recovery for unfocused pinned windows. Tested popup-only `no_anim = true` on matched 100-attempt Release runs (`67.37 ms` vs `66.98 ms` default P50) and rejected it because it gave no readiness gain. Verified on isolated Hyprland `0.57.2` plus headless Sway `1.12` smoke check. |
| X11 | Partially implemented, **untested locally** | [activate_from_hotkey_traced](../src/gui/window.rs) now checks `board.activated` before querying `has_native_focus`, and `observe_activation` in [board.rs](../src/gui/board.rs) skips `has_native_focus` while `VisibilityPhase::Hiding` is active (covered by unit tests). The `_NET_ACTIVE_WINDOW` `.check()` removal experiment in [x11.rs](../src/gui/x11.rs) was left untouched because `Xephyr`/`Xvfb`/`xdotool` are unavailable on this host to run [X11 focus and drag checks](testing.md#native-x11-popup-focus-regression). |
| Windows | Implemented, **untested locally** | [window_geometry_snapshot](../src/gui/utils.rs) reuses `IsIconic` and `GetWindowRect` to skip `SetWindowPos` when the non-iconic outer rectangle already matches target geometry, and [activate_popup](../src/gui/board/actions.rs) keeps custom geometry when refocusing an already active pinned popup. Covered by cross-platform unit and GPUI tests; mixed-DPI, [RDP reconnect](windows-rdp-dpi.md) and live timing checks remain untested locally. |
| macOS | **Untested locally** | No macOS host was available for live measurement or native verification; existing deferred AppKit activation and hide ordering remain unchanged. |

## Measured results (Hyprland 0.57.2)

Measured on Linux x86_64 (`7.3.6-17-omarchy`), 12th Gen Intel Core i5-1240P, Intel Alder Lake-P GT2 (Iris Xe Graphics), isolated nested Hyprland `0.57.2` (`WAYLAND-1` 60 Hz, `scale = 1`, default animations enabled, private XDG dirs, `DISPLAY` unset), comparing matched Release builds with compilation stopped:

- **Baseline binary (`ropy-baseline`, pre-optimization tree + opt-in trace only):** SHA-256 `625939cadf777e98497cb45413bd7f22b7f100f1f5ee0e1e2a1618a86903981c`
- **Final binary (`ropy-final`):** SHA-256 `ed7f7638ab8df9629738c1877c296f88e6a59225f946ca2f16fedf0cbc0d91d3`

Every row below completed with `0` leaked keys to the target window and `100%` success on both binaries. `ready_presented` is `max(wp_presentation scanout, keyboard_ready)` per attempt from shortcut key down (`CLOCK_MONOTONIC`).

| Condition | n | Baseline `ready_presented` P50 / P95 | Final `ready_presented` P50 / P95 | Final `keyboard_ready` P50 / P95 | Spinner flashes (Base → Final) | Hyprland focus IPC (Base → Final) |
| --- | ---: | --- | --- | --- | --- | --- |
| Warm List, 100 text | 100 | 83.81 / 87.30 ms | 66.49 / 69.22 ms | 39.39 / 45.09 ms | 100 → 0 | 100 → 0 |
| Warm List, 1,000 text | 50 | 84.48 / 86.97 ms | 66.09 / 69.27 ms | 38.48 / 44.04 ms | 50 → 0 | 50 → 0 |
| Warm List, 10,000 text | 50 | 83.15 / 86.98 ms | 66.14 / 69.14 ms | 39.07 / 44.29 ms | 50 → 0 | 50 → 0 |
| Warm Grid, 100 (20 images) | 50 | 83.49 / 86.51 ms | 66.33 / 69.53 ms | 39.96 / 46.59 ms | 50 → 0 | 50 → 0 |
| Hidden text capture (List 100) | 20 | 83.89 / 87.00 ms | 66.58 / 69.35 ms | 39.22 / 41.32 ms | 20 → 0 | 20 → 0 |
| Hidden image capture (Grid 100) | 20 | 78.14 / 92.22 ms | 60.40 / 63.45 ms | 39.52 / 45.05 ms | 20 → 0 | 20 → 0 |
| Warm List 100 after 30 s idle | 10 | — | 66.34 / 68.01 ms | 41.28 / 46.67 ms | — → 0 | — → 0 |

Warm List 100 stage breakdown (P50 from shortcut key down):

| Milestone | Baseline P50 | Final P50 |
| --- | ---: | ---: |
| `trigger` → `ui_dispatch` | 0.33 ms | 0.31 ms |
| `history_ready` | 33.50 ms | 0.35 ms |
| `rule_prepare` | 197.5 µs | 0.0 µs |
| `window_open_ms` (`WaylandWindow::new` + `WgpuRenderer::new`) | 28.91 ms | 29.20 ms |
| `board_attach_us` (including `SettingsEditor::new` 53.5 µs) | 84.5 µs | 70.5 µs |
| `content_paint` (first real history frame) | 37.38 ms | 32.59 ms |
| `focus_completed` (`wl_keyboard::enter`) | 35.00 ms (on spinner) | 37.59 ms (on content) |
| `keyboard_ready` (`Down` → `select_next`) | 38.46 ms | 39.39 ms |
| `frame_callback` (`wl_surface.frame`) | 51.68 ms | 54.28 ms |
| `frame_presented` (`wp_presentation` scanout) | 83.81 ms | 66.49 ms |

Additional isolated verification on `ropy-final`:

- **Tracing overhead (List 100, n=30 external `wl_keyboard::leave`):** `37.52 ms` P50 with `ROPY_TRACE_ACTIVATION=1` vs `37.59 ms` P50 with tracing disabled.
- **Cold first open (List 100 / 1,000 / 10,000):** `76.8–88.8 ms` presented with `0` spinner flashes (down from `102.9–104.9 ms` with spinner flashes).
- **Fixed-deadline type-ahead (List 100, n=20 each):** `0/20` at 33 ms (`20` leaked, before map completes at ~37 ms), `19/20` at 45 ms (`1` leaked), `20/20` at 55 ms (`0` leaked).
- **Correctness:** passed isolated marker/sentinel clipboard confirmation after warm open and hidden capture, search clear on Escape dismissal, `scripts/tests/hyprland_popup_fixture.py`, `test_live_hyprland_popup_rule_reuse_reload_and_cleanup`, headless Sway `1.12` hidden startup plus `--show` mapping/focus, and both [history workloads](search-performance.md#分页工作负载) (`test_history_fixed_paging_workload` confirming `0` scans / `0` reads on warm cache hit, `0` scans / `100` reads on page-2 continuation, and `1` scan / `100` reads on hidden-capture miss across 200, 10,000 and 100,000 records; `test_history_long_scroll_workload` steady at 117 MiB RSS).
- **Resources (500 show/hide cycles + 30 hidden captures):** `VmRSS` moved from `104,192 KiB` to `104,876 KiB` (`+684 KiB` / `+1.37 KiB` per cycle) and `105,220 KiB` after 30 hidden captures (`+20 ms` total CPU for all 30 hidden captures).

## Comparison and acceptance procedure

Use the [isolated desktop procedure](../.agents/skills/cross-platform-gui-e2e-test/SKILL.md) with disposable profiles, synthetic history and a private clipboard. Compare matched Release builds on the same machine after compilation stops. Record revision, local changes, binary digest, OS, backend, window manager or compositor, GPU, refresh rate, scaling and animation settings. Use Debug only to explain development overhead.

- **Latency:** warm up, then collect at least 100 attempts per warm condition where practical. Report attempts, successes, P50, P95 and maximum for completed activations, and count timeouts and missing focus as failures. Separate List and Grid layouts, text-only fixtures and mixed fixtures with visible image thumbnails, first open, 30 seconds idle, new text or image captured while hidden, and histories of 100, 1,000 and 10,000 records.
- **Correctness:** cover list and grid, cleared search, changed filters, deep scrolling, continuation after reopen and pending writes. After a capture commits while hidden, reopen and press Enter immediately. Verify the expected record reached the clipboard using the [marker and sentinel checks](release-acceptance.md#required-smoke-scenarios). Reject stale copies, lost keystrokes, blank or spinner flashes on cache hits, duplicate windows and focus regressions.
- **Resources:** compare hidden CPU and resident memory before and after 500 show/hide cycles, and during background clipboard captures while hidden.

Run [native Wayland](testing.md#native-wayland-integration) separately per compositor; Sway does not validate Hyprland. Mark unavailable environments untested.

## When to stop

Stop on each backend once it meets the latency targets without correctness or resource regressions, or once remaining time is dominated by upstream GPUI work.

On native Wayland (Hyprland `0.57.2`), Ropy-side work is now `< 1 ms` (`trigger` → `ui_dispatch` `0.31 ms`, `history_ready` `0.35 ms`, `rule_prepare` `0.0 µs`, `board_attach` `70.5 µs`) and spinner flashes are eliminated (`-17.0` to `-28.8 ms` improvement). The remaining gap to the `≤ 33 ms` P50 / `≤ 50 ms` P95 Wayland target is dominated by GPUI's `WaylandWindow::new` → `WgpuRenderer::new` recreating shader modules, render pipelines and `WgpuAtlas` on every transient reopen (`29.20 ms` P50 / `34.97 ms` P95), followed by compositor map/focus (`~6 ms`) and 60 Hz scanout (`~16.7 ms`). Reaching `≤ 33 ms` P50 on native Wayland therefore belongs in upstream GPUI (`gpui_platform_linux` / `gpui_renderer_wgpu`), either by retaining `WgpuRenderer` pipelines and `WgpuAtlas` across transient surfaces (`unconfigure_surface` / `replace_surface`) or by adding native Wayland surface hide/remap support. Do not simulate hiding with a transparent or off-screen window.
