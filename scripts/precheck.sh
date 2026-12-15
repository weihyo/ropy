#!/usr/bin/env bash
set -euo pipefail

# Usage:
#   scripts/precheck.sh                  # local: fix formatting, then all checks
#   scripts/precheck.sh --check          # CI: verify without changing files
#   scripts/precheck.sh --check --light  # formatting, resources, scripts
#   scripts/precheck.sh --check --rust   # clippy, tests, documentation
#   scripts/precheck.sh --check --clippy # only the two Clippy runs

CHECK_ONLY=0
PHASE=all
for arg in "$@"; do
	case "$arg" in
	--check) CHECK_ONLY=1 ;;
	--light | --rust | --clippy)
		if [[ "$PHASE" != all ]]; then
			echo "Choose only one of --light, --rust or --clippy" >&2
			exit 2
		fi
		PHASE="${arg#--}"
		;;
	*)
		echo "Unknown precheck option: $arg" >&2
		exit 2
		;;
	esac
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# Honor make's CARGO override, including wrappers such as "rtk cargo".
if [[ -n "${CARGO:-}" ]]; then
	read -r -a cargo_cmd <<<"$CARGO"
elif command -v rtk &>/dev/null; then
	cargo_cmd=(rtk cargo)
else
	cargo_cmd=(cargo)
fi

run_clippy() {
	# Enabling the demo and driver can hide unused code in the default build.
	echo "Clippy: default features"
	"${cargo_cmd[@]}" clippy --locked --workspace --all-targets -- -D warnings
	echo "Clippy: all features"
	"${cargo_cmd[@]}" clippy --locked --workspace --all-targets --all-features -- -D warnings
}

if [[ "$PHASE" == clippy ]]; then
	run_clippy
	exit 0
fi

if [[ "$PHASE" != rust ]]; then
	if [[ $CHECK_ONLY -eq 1 ]]; then
		"${cargo_cmd[@]}" fmt --all --check
	else
		"${cargo_cmd[@]}" fmt --all
		if command -v shfmt &>/dev/null; then
			shfmt -w ./**/*.sh
		fi
	fi

	# Fail on inexpensive checks before compiling any application code.
	python3 scripts/check/check_i18n.py
	python3 scripts/check/check_icons.py
	python3 scripts/check/check_themes.py
	python3 scripts/check/check_markdown.py
	python3 scripts/check/check_agent_skills.py
	python3 -m unittest discover -s scripts/tests
fi

if [[ "$PHASE" != light ]]; then
	python3 scripts/check/check_core_dependencies.py
	run_clippy
	# Default targets cover unit, integration and doc tests. Criterion benchmark
	# binaries are built by Clippy above and run only by `make bench-search`.
	"${cargo_cmd[@]}" test --locked --workspace --all-features
	if [[ "$(uname -s)" == Linux ]]; then
		if ! command -v dbus-run-session &>/dev/null; then
			echo "Linux precheck requires dbus-run-session; install your distribution's D-Bus tools." >&2
			exit 1
		fi
		echo "Testing Linux tray on a private session bus"
		dbus-run-session -- "${cargo_cmd[@]}" test --locked -p ropy test_tray_without_gtk_initializes_refreshes_and_drops -- --ignored
	fi
	RUSTDOCFLAGS="-D warnings" "${cargo_cmd[@]}" doc --locked --workspace --no-deps
fi
