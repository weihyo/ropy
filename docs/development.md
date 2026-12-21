# Development

Use this guide to prepare a source checkout and run local commands. For patch submission, follow [contribution-flow](../.agents/skills/contribution-flow/SKILL.md); for test selection and CI, see [Testing](testing.md). Commands below run from the repository root.

## Prerequisites

- Install Rust with rustup. The stable compiler, rustfmt and Clippy components are pinned in [rust-toolchain.toml](../rust-toolchain.toml); run `rustup show active-toolchain` in the checkout to install them.
- Install Python 3.11+ for resource checks and script tests.
- Make targets require GNU Make, Bash and `awk`. On Windows, use a compatible shell such as MSYS2; native Windows builds still require the Windows toolchain.
- Install the native build dependencies for your platform. For Linux, start with `[dependencies.apt]` in [release-targets.toml](../release-targets.toml). On Ubuntu 24.04, also install `libfontconfig-dev` for `fontconfig.pc`. Linux precheck requires `dbus-run-session` (Ubuntu package `dbus`). To reproduce the [Linux desktop CI test stage](testing.md#reproduce-a-ci-job), install `xvfb`, `xauth` and `timeout` (from `coreutils`).
- macOS bundling and promotional capture require Xcode command-line tools. Windows resource generation requires a Windows host; cross-OS builds with a Windows host or target are rejected.

## Build and run

```sh
git clone https://github.com/weihyo/ropy.git
cd ropy
cargo build --locked --release
./target/release/ropy
```

The final path assumes Cargo's default native target directory. If you configure a target or output directory, launch the executable from that output instead. Normal startup accesses your user configuration and clipboard history; use the [isolated GUI procedure](../.agents/skills/cross-platform-gui-e2e-test/SKILL.md) for testing.

Ropy starts hidden. Open it with the activation shortcut or tray; Linux also supports `ropy --show`. Native Wayland has compositor-specific [activation and clipboard requirements](wayland.md).

## Command entry points

Run `make` or `make help` for the available targets. The [Makefile](../Makefile) shares formatting checks, Clippy, workspace tests and rustdoc commands with [the CI script](../scripts/ci.sh).

| Command | Purpose |
| --- | --- |
| `make build` / `make build-release` | Build the default desktop package in debug / release mode |
| `make run` | Build and launch the debug application |
| `make check` | Check all workspace targets with all features enabled |
| `make clippy` | Lint all workspace targets with default features, then with all features. Fail on warnings in either run |
| `make test` | Run workspace unit, integration and doc tests with all features enabled |
| `make fmt` / `make fmt-check` | Format or check Rust across the workspace |
| `make doc` | Generate workspace rustdoc with warnings treated as errors |
| `make precheck` | Format locally, then run the complete pre-commit gate |
| `make clean` | Remove Cargo build artifacts |

Use `CARGO` to select a Cargo wrapper, for example `make test CARGO="rtk cargo"`. Local precheck uses `rtk cargo` when available unless you set `CARGO`. The root desktop package is the default Cargo member. Use `--workspace` for both members, `-p ropy` for the desktop or `-p ropy-core` for the portable core. See [Architecture](architecture.md).

Cargo downloads [clipkit](https://crates.io/crates/clipkit) from crates.io. No sibling checkout is required. When upgrading it, update the [X11 benchmark](../scripts/bench/clipboard/Cargo.toml) pin and both lockfiles so CI tests the same release as Ropy.

For performance commands and measurement boundaries, use [release benchmarks](benchmarks.md) and [search benchmarks](search-performance.md). Do not run timing comparisons alongside compilation.

## Optional tool and hook setup

Install [uv](https://docs.astral.sh/uv/getting-started/installation/) before running:

```sh
make setup
```

[scripts/init.sh](../scripts/init.sh) installs cargo-binstall, the hk version declared by `min_hk_version` in [hk.pkl](../hk.pkl), cargo-release and cargo-outdated. `hk.pkl` loads `hk:/Config.pkl` and `hk:/Builtins.pkl` directly from the `hk` binary pinned by `min_hk_version`. The script replaces the existing pre-commit hook; review it before running in a checkout with custom hooks.

YAML, TOML and JSON hooks use `uvx` with pinned parsers. Run `hk check --all` to check files or `hk fix --all` to fix them. Hooks leave fixes unstaged and fail the commit so you can review and stage them before retrying. The official GPUI skill snapshots are excluded from formatting fixes.

## Before submitting

Select the precheck gate and non-mutating `--check` options using [Precheck and CI](testing.md#precheck-and-ci), which owns the light and Rust phases, required CI checks and native test pointers.

Precheck's lightweight phase validates relative Markdown links and heading anchors, and it verifies the vendored GPUI Kit skill snapshots against `.agents/official-snapshots.json`. It does not check prose, code fences or external URLs, so still review those and run `git diff --check`; the documentation step builds Rust API documentation, not native GUI acceptance. Documentation ownership and evidence requirements live in [project-doc](../.agents/skills/project-doc/SKILL.md).
