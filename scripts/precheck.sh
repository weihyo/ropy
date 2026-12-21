#!/usr/bin/env bash
set -euo pipefail

# Usage:
#   scripts/precheck.sh                  # local: fix formatting, then all checks
#   scripts/precheck.sh --check          # run both local phases without changing files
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

# Honor explicit CARGO overrides and keep the local rtk fallback for every stage.
if [[ -z "${CARGO:-}" ]] && command -v rtk &>/dev/null; then
	export CARGO="rtk cargo"
fi

if [[ "$PHASE" == clippy ]]; then
	exec ./scripts/ci.sh lint
fi

if [[ "$PHASE" != rust ]]; then
	if [[ $CHECK_ONLY -eq 1 ]]; then
		./scripts/ci.sh fmt
	else
		read -r -a cargo_cmd <<<"${CARGO:-cargo}"
		"${cargo_cmd[@]}" fmt --all
		if command -v shfmt &>/dev/null; then
			shfmt -w scripts
		fi
	fi

	# Fail on inexpensive checks before compiling any application code.
	python3 scripts/check/check_i18n.py
	python3 scripts/check/check_themes.py
	python3 scripts/check/check_markdown.py
	python3 scripts/check/check_agent_skills.py
	python3 -m unittest discover -s scripts/tests
fi

if [[ "$PHASE" != light ]]; then
	python3 scripts/check/check_core_dependencies.py
	./scripts/ci.sh lint
	./scripts/ci.sh test-workspace
	if [[ "$(uname -s)" == Linux ]]; then
		./scripts/ci.sh test-tray
	fi
	./scripts/ci.sh doc
fi
