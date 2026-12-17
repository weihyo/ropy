#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if ! command -v python3 &>/dev/null || ! python3 -c 'import tomllib' 2>/dev/null; then
	echo "Python 3.11+ (with tomllib) is required before running setup." >&2
	exit 1
fi

read_dist_version() {
	python3 - <<'PY'
import tomllib

with open("dist-workspace.toml", "rb") as source:
    version = tomllib.load(source).get("dist", {}).get("cargo-dist-version", "")
if isinstance(version, str):
    print(version)
PY
}

DIST_VERSION="$(read_dist_version)"
if [[ -z "$DIST_VERSION" ]]; then
	echo "dist-workspace.toml must declare [dist].cargo-dist-version; setup installs the matching cargo-dist version from it." >&2
	exit 1
fi
# Install the hk version declared by the project; hk supplies the Pkl modules.
HK_VERSION="$(sed -n 's/^min_hk_version = "\(.*\)"$/\1/p' hk.pkl)"
if [[ -z "$HK_VERSION" ]]; then
	echo "hk.pkl must declare min_hk_version; setup installs the matching hk version from it." >&2
	exit 1
fi

# Parser hooks use uv's isolated Python tool environments.
if ! command -v uvx &>/dev/null; then
	echo "Install uv before running setup: https://docs.astral.sh/uv/getting-started/installation/" >&2
	exit 1
fi

# Base dependencies
cargo install cargo-binstall

# Other dependencies
cargo binstall "hk@$HK_VERSION" "cargo-dist@$DIST_VERSION" cargo-release cargo-outdated

# For pre-commit hooks
# Replace the previous hook script, including on Git with config-based hooks.
hk install --legacy --force
