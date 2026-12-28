# Testing

Use this guide to choose local checks, reproduce CI and identify tests that need an isolated desktop. Prepare dependencies with [Development](development.md). Commands run from the repository root unless stated otherwise. Unit tests and protocol fixtures do not replace [release package acceptance](release-acceptance.md).

## Test design

- Name test functions `test_<object>_<scenario>_<expected>`.
- Use `rstest` for parameterized cases and `tempfile` for filesystem isolation.
- Place each test at the layer that owns the behavior: core tests for storage, search and settings; GPUI tests for window, board and hotkey behavior.
- Cover the failure and recovery path next to the happy path. A test that cannot fail adds maintenance cost without diagnostics.
- Pass the active locale explicitly; tests and offline fixtures do not read the shared locale global.

A behavior change needs a test that fails without it. Doc tests and a clean Clippy run do not replace that test, and headless tests do not replace the native evidence described below.

## Precheck and CI

Choose the gate by what the change contains. Code, checks, templates, configuration and assets need `./scripts/precheck.sh`; Markdown and agent instructions alone use `./scripts/precheck.sh --check --light`. The local light check does not select the hosted CI plan. Every PR must pass the required checks before merge.

The full gate formats locally, checks resources, Markdown links and script tests, then checks core dependency boundaries, runs Clippy, all-feature tests whose default targets cover unit, integration and doc tests, and documentation checks across the workspace. Clippy covers the compiler checks, so a separate `cargo check` is unnecessary. Criterion benchmark binaries are type-checked by Clippy but not executed by the gate; `make bench-search` runs them.

Use these [precheck](../scripts/precheck.sh) commands to check locally without modifying files:

- `./scripts/precheck.sh --check --light` verifies Rust formatting, i18n, themes, Markdown links and anchors, the vendored GPUI Kit skill snapshots and script tests before compilation.
- `./scripts/precheck.sh --check --rust` runs core dependency-boundary checks (`check_core_dependencies.py`), Clippy, tests, the isolated Linux tray regression and documentation checks.
- `./scripts/precheck.sh --check --clippy` or `make clippy` runs only Clippy. It checks every workspace target with default features first, then with all features. Both runs deny warnings. Enabling Demo and Driver can hide unused code in the default build.
- `./scripts/precheck.sh --check` runs both local phases. It does not run every platform-specific CI check.

### Reproduce a CI job

[Ropy CI](../.github/workflows/ci.yml) classifies the PR in parallel with `light-check`, which runs `./scripts/precheck.sh --check --light`. This calls [`scripts/ci.sh`](../scripts/ci.sh) for formatting, so a missing script fails before the shared workflow can fall back to generic Cargo defaults. After the light check passes, `core` and `desktop` can run in parallel. The desktop build also waits for classification.

- `core` runs `python3 scripts/check/check_core_dependencies.py` and `cargo test --locked -p ropy-core --all-features` on Linux without installing desktop libraries.
- `desktop` calls `weihyo/workflows/.github/workflows/rust-ci.yml@v2`. It always runs Actions lint and the Linux stages (`fmt`, `lint`, `doc` and `test`) first. When `plan` is `full` and Linux succeeds, Stage 2 runs `lint` and `test` on the centralized macOS and Windows runners.

Non-platform PRs matching `ci-scope@v2`'s built-in allowlist (and lockfile-free pushes to `main`) use the Linux-only `fast` plan. Code PRs, lockfile updates on `main`, manual dispatches and weekly schedules use `full`. Release tags verify full 3-OS coverage for the exact Git tree via `release-verify.yml@v2`.

To reproduce the desktop test stage, run `./scripts/ci.sh test` on the affected OS. On macOS and Windows it builds all targets with all features before running the workspace suite. On Linux it first checks [clipkit transfers on private X11 displays](#native-clipboard-tests), then runs the workspace suite, the [private D-Bus tray test](#linux-tray-backend) and the [large cached-PNG test](#native-clipboard-tests). This stage requires the [platform dependencies](development.md#prerequisites). Use `make test` for the workspace suite alone.

Ropy's [required aggregate check](releasing.md#main-branch-protection) requires a valid plan and successful classification, `light-check`, `core` and all scheduled desktop jobs. A failed, skipped or cancelled dependency blocks it. These checks do not replace packaged GUI tests.

## Packaged desktop test builds

Use **Actions → Desktop test artifacts → Run workflow** to package an untagged branch before GUI validation. Select the workflow branch and optionally enter a branch, tag or full commit SHA in `ref`; leaving it blank packages the selected workflow revision. Set `macos_arm64` to `true` (`-f macos_arm64=true`) to also package macOS ARM64 alongside the default Linux x86-64 and Windows x86-64 builds. Set `full_release_rehearsal` to `true` (`-f full_release_rehearsal=true`) to package all four targets and assemble the complete 16-asset release set (requiring a matching changelog section) without creating a tag, draft or release. The workflow must first exist on the default branch for the manual dispatch entry to be available.

```bash
gh workflow run desktop-test.yml --ref main -f ref=<commit-sha>
# Include macOS ARM64 DMG and app archive:
gh workflow run desktop-test.yml --ref main -f ref=<commit-sha> -f macos_arm64=true
# Full four-target release rehearsal:
gh workflow run desktop-test.yml --ref main -f ref=<commit-sha> -f full_release_rehearsal=true
gh run list --workflow desktop-test.yml
gh run download <run-id> --dir /tmp/ropy-desktop-test
```

The workflow resolves the source to one commit before starting the native builds through the shared `.github/workflows/build-release-artifacts.yml` workflow. In default mode, each Linux x86-64 and Windows x86-64 `desktop-test-<target>-<commit>` artifact contains the platform archive, its `.sha256` checksum, `target-manifest-<target>.json` and `source-revision.txt`. When `macos_arm64` is enabled, `desktop-test-aarch64-apple-darwin-<commit>` contains `ropy-aarch64-apple-darwin.tar.xz`, `ropy-aarch64-apple-darwin.tar.xz.sha256`, `ropy-aarch64-apple-darwin.dmg`, `ropy-aarch64-apple-darwin-app.tar.xz`, `ropy-aarch64-apple-darwin-app.tar.xz.sha256`, `SHA256SUMS`, `target-manifest-aarch64-apple-darwin.json` and `source-revision.txt`. In full rehearsal mode, `desktop-test-full-rehearsal-<commit>` contains all 16 assembled release assets alongside `release-metadata.json`, `release-notes.md` and `source-revision.txt`. Artifacts expire after seven days. Verify the checksum and record the source revision before transferring the package to a clean GUI test environment. These builds use the selected source's `release-targets.toml`, native runners and system dependencies; they do not create tags or GitHub Releases.

## GPUI Kit Driver

Run `cargo test --locked -p ropy --features driver test_driver_` for headless checks of the startup guard, all four isolated Driver fixtures (promo, demo and list/grid paging) and offscreen promotional screenshot checks. The [native Driver check](gpui-kit-driver.md#run-the-driver-checks) requires a separate desktop and is excluded from the default test run. It verifies the stdin transport and automatic window registration, not native clipboard or global shortcuts.

## Promotional captures

On macOS, run `./scripts/capture-promo.sh` with `GPUI_KIT_DRIVER` unset to test the [offscreen Driver capture](promo-screenshots.md). Check that the script saves only `ropy-hero.png` and that both windows use English. The dark grid should show all eight cards without covering the light list's text or logo. This checks Metal rendering, not native window behavior or clipboard integration.

## Architecture boundaries

The lightweight gate includes `scripts/tests/test_architecture.py`. It rejects presentation dependencies in repository/settings modules and GPUI runtime references in clipboard I/O. This source-level check protects the module seams described in [Architecture](architecture.md); behavioral tests remain responsible for persistence, capture acknowledgement, settings recovery and UI interactions.

## Workspace commands

Makefile check, test, Clippy and documentation targets explicitly select the whole workspace; formatting targets use `--all`. Build and run targets keep the desktop application as their default member.

Image capture tests exercise abandoned staging, failed database commits, partial file installation and preservation of existing same-hash payloads. GPUI context tests cover history paging, search, selection, background refresh, storage limit changes and clearing history with a request pending. [Window tests](../src/gui/board/ui_tests/history/window.rs) check the 500-summary limit, reverse reads, retries, stale results and repeated captures. [Refresh tests](../src/gui/board/ui_tests/history/refresh.rs) cover navigation during reads, viewport boundaries, sparse queries, offscreen selections and backward reads after continuation errors. Run the [paging workloads](search-performance.md#分页工作负载) separately to measure candidate reads, latency and process memory.

On a [disposable desktop](release-acceptance.md), run the [native Driver fixtures](gpui-kit-driver.md#run-the-driver-checks) for list and grid scrolling, dragging and transient window recreation. To check resident popup behavior and OS integration separately, set the limit to 1,200, capture 1,000 distinct records and scroll or drag across records 100 and 200 in both layouts. Reach the last record, then return to the first page. Verify that both layouts show the correct records and that preview and copy return the original content. Hide and reopen the popup after a new capture. Verify that the newest record appears and a search can reach the oldest record without scrolling.

- `cargo test --locked -p ropy-core`: run core unit tests, public API integration tests and doctests without compiling GPUI or native clipboard integration.
- `cargo test --locked -p ropy clipboard::`: test Ropy's capture and write policies without changing the system clipboard.
- `cargo test --locked --workspace --all-features`: run all packages, including the desktop tests that use the core `test` feature for fault injection. The default target selection covers unit, integration and doc tests without executing the Criterion benchmark binaries.
- `python3 scripts/check/check_core_dependencies.py`: check both library boundaries and the desktop graph, including platform-specific and test dependencies.
- `python3 scripts/check/check_markdown.py`: verify relative links and heading anchors in repository Markdown, skipping the vendored GPUI Kit snapshots.
- `python3 scripts/check/check_agent_skills.py`: verify both vendored snapshot digests against `.agents/official-snapshots.json`, and that the adapter records the manifest commit, the declared `gpui-kit` version and the locked `gpui` version.
- `make fmt-check`: check formatting across the workspace.

The precheck uses explicit `--workspace` selection because the default member is still the root desktop application.

## Native clipboard tests

Linux CI runs `cargo test --locked -p ropy --all-features test_write_image_submits_valid_cached_png_larger_than_read_budget -- --ignored` separately because the fixture exceeds 64 MiB. The test verifies that a valid cached PNG reaches the writer without touching the system clipboard.

Linux CI runs `bash scripts/bench/clipboard/run.sh clipkit` to verify cross-process text and PNG transfers on isolated X11 displays. It checks the payloads, not performance thresholds. The [architecture checks](../scripts/tests/test_architecture.py) require the benchmark and the application to resolve the same crates.io release.

For backend tests, check out the [clipkit repository](https://github.com/weihyo/clipkit) at the version in [Cargo.lock](../Cargo.lock) and follow its [native test instructions](https://github.com/weihyo/clipkit#native-tests). Use private pasteboards on macOS. The Windows and Linux tests **replace the clipboard** and require an isolated desktop without clipboard synchronization. To test Ropy's capture, focus and paste behavior, use [release acceptance](release-acceptance.md) or a [private Wayland session](wayland-vm.md).

To compare native X11 transfers, run `bash scripts/bench/clipboard/run.sh` on Linux with `xvfb-run`, `xauth` and GNU `timeout`. The [benchmark](../scripts/bench/clipboard/src/main.rs) has its own Cargo workspace and lockfile. It unsets inherited displays and starts a private X server for each case. See [workloads and measurement limits](../scripts/bench/clipboard/README.md) before comparing results.

## Release benchmarks

See [Release benchmark baseline](benchmarks.md) for `make bench`, version comparison, measurement boundaries and release artifact size reports.

## Native X11 popup focus regression

On an [isolated X11 desktop](../.agents/skills/cross-platform-gui-e2e-test/references/linux-local.md), start Ropy with disposable data, open another application to receive focus, and show one unpinned Ropy window. With `WAYLAND_DISPLAY` unset and `DISPLAY` pointing only to that test desktop, run:

```sh
python3 scripts/test_popup_focus.py --output /tmp/ropy-popup-focus
```

The script requires `xdotool` and `xwininfo`; use `--hotkey` if the activation shortcut differs from Ctrl+Shift+D. It leaves the pointer inside the popup, dismisses with Escape and the activation shortcut, and checks that each subsequent shortcut restores both mapping and actual keyboard focus for three cycles. Native focus/map observations are saved even on failure. This protects against stale GPUI activation after X11 `FocusIn(detail=NotifyPointer)` notifications. It is a manual native regression, not part of the headless precheck or a substitute for packaged GUI acceptance. Also run `scripts/test_window_drag.py` when changing native focus handling to cover window-manager keyboard grabs.

## Native Wayland integration

For Linux window, shortcut or clipboard changes, follow the isolated VM procedure in [wayland-vm.md](wayland-vm.md) and the capability boundaries in [wayland.md](wayland.md). Use a native Wayland editor, disable XWayland and unset `DISPLAY`; an X11 clipboard test does not verify native Wayland behavior.

Exercise hidden startup, repeated popup reconstruction, clipboard capture while hidden, search, both confirmation modes and focus restoration. Record the compositor version, source revision, binary digest and activation policy alongside the results. Test pinned-window reactivation separately from a newly mapped window.

Run the portal fixture's accept, deny, pending and startup modes for changes to shortcut registration or activation-token handling. This fixture validates the client protocol contract; it does not replace testing a real desktop portal. Report untested desktops and infrastructure blockers explicitly. Passing CI alone does not certify GNOME, KDE, Niri or Hyprland GUI behavior.

## Linux tray backend

Linux uses the KSNI backend without GTK or AppIndicator. Run its lifecycle regression on a private session bus so it cannot register on your desktop:

```bash
dbus-run-session -- cargo test --locked -p ropy test_tray_without_gtk_initializes_refreshes_and_drops -- --ignored
```

The Rust phase of precheck runs this on Linux, separately from the ordinary unit suite. Install `dbus-run-session` (the `dbus` package on Ubuntu) before running precheck; a missing session-bus tool fails the check rather than skipping tray coverage. It verifies tray creation, stable identity and title, icon properties, localized menu labels, separator placement, all four menu events before and after menu replacement, and teardown without GTK initialization. Real desktop panel rendering, opening application panels from menu actions and panel restart recovery still require GUI validation with a StatusNotifierItem host.

## Reproducible CI gates

The Rust compiler, rustfmt and Clippy share the stable version and components declared in `rust-toolchain.toml`. Install them before local verification:

```sh
rustup show active-toolchain
```

Makefile and precheck Rust validation commands use `--locked`. Dependency changes must include the reviewed `Cargo.lock` update. Upgrade the shared toolchain deliberately in `rust-toolchain.toml`, then run `make fmt` and the full precheck.

Formatting uses stable rustfmt defaults; imports stay sorted within each explicit group. The formatter does not regroup standard-library, external and local imports, and it does not merge crate-level `use` statements.

Main branch protection is server configuration, not something workflow YAML enables itself. See [main branch protection](releasing.md#main-branch-protection) for the required checks and the reviewed API payload. See [Release acceptance](release-acceptance.md) for the manual package smoke gate and its evidence requirements; CI unit tests alone do not certify a release.
