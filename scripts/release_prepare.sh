#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

cd "$REPO_ROOT"

read_package_version() {
	python3 - <<'PY'
import sys
import tomllib
from pathlib import Path

try:
    with Path("Cargo.toml").open("rb") as source:
        data = tomllib.load(source)
except (OSError, tomllib.TOMLDecodeError) as error:
    sys.exit(f"Error: failed to read Cargo.toml: {error}")

version = data.get("package", {}).get("version")
if not isinstance(version, str) or not version:
    sys.exit("Error: failed to resolve [package].version from Cargo.toml")
print(version)
PY
}

if [[ "${DRY_RUN:-false}" == "true" ]]; then
	echo "Skipping release preparation during cargo release dry-run."
	exit 0
fi

if [[ -n "${NEW_VERSION:-}" ]]; then
	release_version="$NEW_VERSION"
else
	release_version="$(read_package_version)"
fi

if [[ -z "$release_version" ]]; then
	echo "Error: failed to resolve release version from Cargo.toml" >&2
	exit 1
fi

# Refuse before this hook mutates files. cargo-release may already have bumped
# the package version; cancellation must report failure to stop its next steps.
if ! read -p "Continue with release? [Y/n] " -n 1 -r confirm; then
	echo -e "\nRelease cancelled."
	exit 1
fi
confirm="${confirm:-y}"
if [[ ! "$confirm" =~ ^[Yy]$ ]]; then
	echo -e "\nRelease cancelled."
	exit 1
fi
echo -e "\nRelease confirmed, continuing..."

if [[ ! -f "release-targets.toml" ]]; then
	echo "Error: release-targets.toml is required for release preparation." >&2
	exit 1
fi

# Validate and prepare CHANGELOG.md promotion and Cargo.toml bundle version
# sync before running precheck.sh.
python3 "$SCRIPT_DIR/release.py" prepare --version "$release_version"

# Check code formatting, linting, and tests after promoting CHANGELOG.md and syncing Cargo.toml
./scripts/precheck.sh

# Validate the release target table, package version sync and expected asset list.
python3 "$SCRIPT_DIR/release.py" plan --mode pr >/dev/null
