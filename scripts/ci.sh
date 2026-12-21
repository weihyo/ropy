#!/usr/bin/env bash
# Read-only stages for the shared Rust workflow and individual local checks.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
read -r -a cargo_cmd <<<"${CARGO:-cargo}"

usage() {
	echo "Usage: $0 <fmt|lint|doc|test|test-workspace|test-tray>" >&2
	exit 2
}

test_workspace() {
	# The default test targets exclude the Criterion benchmark binaries.
	"${cargo_cmd[@]}" test --locked --workspace --all-features
}

test_tray() {
	if ! command -v dbus-run-session &>/dev/null; then
		echo "Linux precheck requires dbus-run-session; install your distribution's D-Bus tools." >&2
		exit 1
	fi
	echo "Testing Linux tray on a private session bus"
	dbus-run-session -- "${cargo_cmd[@]}" test --locked -p ropy test_tray_without_gtk_initializes_refreshes_and_drops -- --ignored
}

[[ $# -eq 1 ]] || usage
case "$1" in
fmt)
	"${cargo_cmd[@]}" fmt --all --check
	;;
lint)
	# Enabling the demo and driver can hide unused code in the default build.
	echo "Clippy: default features"
	"${cargo_cmd[@]}" clippy --locked --workspace --all-targets -- -D warnings
	echo "Clippy: all features"
	"${cargo_cmd[@]}" clippy --locked --workspace --all-targets --all-features -- -D warnings
	;;
doc)
	RUSTDOCFLAGS="-D warnings" "${cargo_cmd[@]}" doc --locked --workspace --no-deps
	;;
test-workspace)
	test_workspace
	;;
test-tray)
	test_tray
	;;
test)
	os="${RUNNER_OS:-$(uname -s)}"
	case "$os" in
	Linux)
		bash scripts/bench/clipboard/run.sh clipkit
		;;
	macOS | Darwin | Windows | MINGW* | MSYS* | CYGWIN*)
		"${cargo_cmd[@]}" build --locked --workspace --all-targets --all-features
		;;
	*)
		echo "Unsupported CI platform: $os" >&2
		exit 2
		;;
	esac
	test_workspace
	if [[ "$os" == Linux ]]; then
		test_tray
		"${cargo_cmd[@]}" test --locked -p ropy --all-features test_write_image_submits_valid_cached_png_larger_than_read_budget -- --ignored
	fi
	;;
*)
	usage
	;;
esac
