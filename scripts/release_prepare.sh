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

if ! command -v dist >/dev/null 2>&1; then
	echo "Error: dist is required for release preparation." >&2
	exit 1
fi

# Validate and prepare CHANGELOG.md promotion and Cargo.toml bundle version
# sync before mutating either file or running precheck.sh.
RELEASE_VERSION="$release_version" python3 - <<'PY'
import datetime
import json
import os
import re
import sys
import tomllib
from pathlib import Path


def prepare_changelog(changelog_path: Path, version: str) -> str | None:
    if not changelog_path.is_file():
        sys.exit("Error: CHANGELOG.md not found.")

    text = changelog_path.read_text(encoding="utf-8")
    release_heading = re.compile(
        rf"^##\s+(?:\[v?{re.escape(version)}\](?:\([^)]*\))?|v?{re.escape(version)})(?:\s[^\n]*)?$",
        re.MULTILINE,
    )
    existing = release_heading.search(text)
    if existing:
        rest = text[existing.end():]
        next_heading = re.search(r"^##\s+", rest, re.MULTILINE)
        body = (rest[:next_heading.start()] if next_heading else rest).strip()
        if not body:
            sys.exit(f"Error: CHANGELOG.md section for {version} is empty.")
        return None

    unreleased = re.search(r"^##\s+\[?Unreleased\]?\s*$", text, re.MULTILINE)
    if not unreleased:
        sys.exit(
            f"Error: CHANGELOG.md must contain a '## Unreleased' or '## [{version}]' section."
        )

    after_unreleased = text[unreleased.end():]
    next_section = re.search(r"^##\s+", after_unreleased, re.MULTILINE)
    section_end = unreleased.end() + next_section.start() if next_section else len(text)
    entries = text[unreleased.end():section_end].strip()
    if not entries:
        sys.exit(
            f"Error: '## Unreleased' in CHANGELOG.md has no entries for {version}; "
            "add user-visible release notes before running release preparation."
        )

    today = datetime.date.today().isoformat()
    prefix = text[:unreleased.start()]
    suffix = text[section_end:].lstrip("\n")
    updated = f"{prefix}## Unreleased\n\n## [{version}] - {today}\n\n{entries}\n"
    if suffix:
        updated += f"\n{suffix}"
    if not updated.endswith("\n"):
        updated += "\n"
    return updated


def prepare_cargo_toml(cargo_path: Path, version: str) -> str:
    if "\n" in version or "\r" in version:
        sys.exit("Error: release version must not contain newlines.")
    if not cargo_path.is_file():
        sys.exit("Error: Cargo.toml not found.")

    text = cargo_path.read_text(encoding="utf-8")
    table_header = re.compile(r"^\s*\[")
    target_header = re.compile(
        r"^\s*\[package\.metadata\.bundle\.bin\.ropy\]\s*(?:#.*)?$"
    )
    version_line = re.compile(
        r"""^(\s*version\s*=\s*)(?:"(?:\\.|[^"\\])*"|'[^']*')(\s*(?:#.*)?\r?\n?)$"""
    )

    lines = text.splitlines(keepends=True)
    in_target = False
    target_tables = 0
    matches = 0
    replacement = json.dumps(version)

    for index, line in enumerate(lines):
        if target_header.match(line):
            target_tables += 1
            in_target = True
            continue
        if table_header.match(line):
            in_target = False
            continue
        if in_target:
            match = version_line.match(line)
            if match:
                lines[index] = f"{match.group(1)}{replacement}{match.group(2)}"
                matches += 1

    if target_tables != 1 or matches != 1:
        sys.exit(
            "Error: expected exactly one version entry in "
            "[package.metadata.bundle.bin.ropy] in Cargo.toml "
            f"(found {target_tables} table(s), {matches} version entry/entries)."
        )

    updated = "".join(lines)
    try:
        parsed = tomllib.loads(updated)
    except tomllib.TOMLDecodeError as error:
        sys.exit(f"Error: updated Cargo.toml is not valid TOML: {error}")

    actual = (
        parsed.get("package", {})
        .get("metadata", {})
        .get("bundle", {})
        .get("bin", {})
        .get("ropy", {})
        .get("version")
    )
    if actual != version:
        sys.exit(
            "Error: failed to verify updated [package.metadata.bundle.bin.ropy].version "
            "in Cargo.toml."
        )
    return updated


version = os.environ["RELEASE_VERSION"]
changelog_path = Path("CHANGELOG.md")
cargo_path = Path("Cargo.toml")

updated_changelog = prepare_changelog(changelog_path, version)
updated_cargo = prepare_cargo_toml(cargo_path, version)

if updated_changelog is not None:
    changelog_path.write_text(updated_changelog, encoding="utf-8")
cargo_path.write_text(updated_cargo, encoding="utf-8")
PY

# Check code formatting, linting, and tests after promoting CHANGELOG.md and syncing Cargo.toml
./scripts/precheck.sh

# Verify dist plan
dist plan
