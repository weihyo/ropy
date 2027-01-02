"""Release planner, packager, assembler and publisher for Ropy (Python 3.11+)."""

from __future__ import annotations

import argparse
from collections.abc import Callable, Sequence
from dataclasses import dataclass
import datetime
import gzip
import hashlib
import json
import lzma
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
from typing import Any
from urllib.parse import quote
import zipfile

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_TARGETS_CONFIG = REPO_ROOT / "release-targets.toml"
DEFAULT_CARGO_TOML = REPO_ROOT / "Cargo.toml"
DEFAULT_CHANGELOG = REPO_ROOT / "CHANGELOG.md"

SEMVER_RE = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)
SHA256_HEX_RE = re.compile(r"^[0-9a-f]{64}$")
SHA256_DIGEST_RE = re.compile(r"^sha256:([0-9a-f]{64})$")
CHECKSUM_LINE_RE = re.compile(r"^([0-9a-fA-F]{64}) [ *](.+)$")
COMMIT_SHA_RE = re.compile(r"^[0-9a-f]{40}$")
VALID_FORMATS = frozenset({"tar.xz", "zip"})
VALID_LAYOUTS = frozenset({"nested", "flat"})
ALLOWED_ZIP_COMPRESSIONS = frozenset({zipfile.ZIP_DEFLATED, zipfile.ZIP_STORED})
TARGET_MANIFEST_PREFIX = "target-manifest-"
DRAFT_LOOKUP_RETRY_DELAYS: tuple[float, ...] = (1.0, 2.0, 4.0, 8.0, 15.0)

# Mach-O, ELF and PE header constants for single-architecture verification.
MACHO_MAGIC_64_LE = 0xFEEDFACF
MACHO_CPU_X86_64 = 0x01000007
MACHO_CPU_ARM64 = 0x0100000C
ELF_MACHINE_X86_64 = 0x3E
ELF_MACHINE_AARCH64 = 0xB7
PE_MACHINE_AMD64 = 0x8664


@dataclass(frozen=True)
class SemVer:
    """SemVer 2.0.0 version with precedence ordering matching Rust's semver crate."""

    major: int
    minor: int
    patch: int
    prerelease: tuple[str, ...]
    build: str

    def precedence_key(
        self,
    ) -> tuple[int, int, int, bool, tuple[tuple[int, int, str], ...]]:
        pre_key = tuple(
            (0, int(ident), "") if ident.isascii() and ident.isdigit() else (1, 0, ident)
            for ident in self.prerelease
        )
        return (self.major, self.minor, self.patch, not self.prerelease, pre_key)


@dataclass(frozen=True)
class TargetSpec:
    """Build and packaging specification for one release target triple."""

    triple: str
    runner: str
    archive_format: str
    archive_layout: str
    binary: str
    macos_bundle: bool = False
    rustflags: tuple[str, ...] = ()

    @property
    def requires_static_crt(self) -> bool:
        return any("+crt-static" in flag for flag in self.rustflags)

    @property
    def os_family(self) -> str:
        if "windows" in self.triple:
            return "windows"
        if self.triple.endswith("-apple-darwin"):
            return "macos"
        if "linux" in self.triple:
            return "linux"
        raise ValueError(f"Unsupported target triple OS: {self.triple!r}")

    def standalone_archive(self, package_name: str) -> str:
        return f"{package_name}-{self.triple}.{self.archive_format}"

    def macos_app_archive(self, package_name: str) -> str | None:
        if not self.macos_bundle:
            return None
        return f"{package_name}-{self.triple}-app.tar.xz"

    def macos_dmg(self, package_name: str) -> str | None:
        if not self.macos_bundle:
            return None
        return f"{package_name}-{self.triple}.dmg"

    def updater_archives(self, package_name: str) -> tuple[str, ...]:
        archives = [self.standalone_archive(package_name)]
        app_archive = self.macos_app_archive(package_name)
        if app_archive is not None:
            archives.append(app_archive)
        return tuple(archives)

    def output_files(self, package_name: str) -> tuple[str, ...]:
        files: list[str] = []
        for archive in self.updater_archives(package_name):
            files.append(archive)
            files.append(f"{archive}.sha256")
        dmg = self.macos_dmg(package_name)
        if dmg is not None:
            files.append(dmg)
        return tuple(sorted(files))


@dataclass(frozen=True)
class ReleaseConfig:
    """Validated release configuration loaded from release-targets.toml."""

    package_name: str
    docs: tuple[str, ...]
    apt_packages: tuple[str, ...]
    default_desktop_test_targets: tuple[str, ...]
    optional_macos_desktop_test_target: str
    targets: tuple[TargetSpec, ...]

    @property
    def target_triples(self) -> tuple[str, ...]:
        return tuple(target.triple for target in self.targets)

    def target_by_triple(self, triple: str) -> TargetSpec:
        for target in self.targets:
            if target.triple == triple:
                return target
        raise ValueError(f"Unknown release target: {triple!r}")

    def expected_updater_assets(self) -> tuple[str, ...]:
        names: set[str] = set()
        for target in self.targets:
            for archive in target.updater_archives(self.package_name):
                names.add(archive)
                names.add(f"{archive}.sha256")
        return tuple(sorted(names))

    def expected_checksum_sum_members(self) -> tuple[str, ...]:
        return tuple(
            [target.standalone_archive(self.package_name) for target in self.targets]
            + ["source.tar.gz"]
        )

    def expected_release_assets(self) -> tuple[str, ...]:
        names: list[str] = []
        for target in self.targets:
            names.extend(target.output_files(self.package_name))
        names.extend(
            [
                "source.tar.gz",
                "source.tar.gz.sha256",
                "sha256.sum",
                "latest.json",
                "bench-sizes.json",
            ]
        )
        unique = sorted(set(names))
        if len(unique) != len(names):
            raise ValueError("Duplicate expected release asset filename detected")
        return tuple(unique)

    def build_matrix(self, triples: Sequence[str] | None = None) -> dict[str, list[dict[str, Any]]]:
        selected = (
            [self.target_by_triple(triple) for triple in triples]
            if triples is not None
            else list(self.targets)
        )
        if not selected:
            raise ValueError("Build matrix must contain at least one target")
        seen: set[str] = set()
        include: list[dict[str, Any]] = []
        for target in selected:
            if target.triple in seen:
                raise ValueError(f"Duplicate target in build matrix: {target.triple!r}")
            seen.add(target.triple)
            include.append(
                {
                    "target": target.triple,
                    "runner": target.runner,
                    "os_family": target.os_family,
                    "archive": target.standalone_archive(self.package_name),
                    "archive_format": target.archive_format,
                    "archive_layout": target.archive_layout,
                    "binary": target.binary,
                    "macos_bundle": target.macos_bundle,
                    "apt_packages": " ".join(self.apt_packages) if target.os_family == "linux" else "",
                }
            )
        return {"include": include}


@dataclass(frozen=True)
class PackageManifest:
    """Validated root package metadata from Cargo.toml."""

    name: str
    version: str
    semver: SemVer
    bundle_version: str


@dataclass(frozen=True)
class ChangelogSection:
    """Extracted release section from CHANGELOG.md."""

    version: str
    date: str | None
    title: str
    body: str


def parse_semver(tag: str, *, allow_v_prefix: bool = False) -> SemVer | None:
    """Parse a SemVer 2.0.0 string, optionally allowing a single leading `v` or `V`."""
    if not isinstance(tag, str) or not tag:
        return None
    cleaned = tag[1:] if allow_v_prefix and tag[0] in ("v", "V") else tag
    match = SEMVER_RE.fullmatch(cleaned)
    if not match:
        return None
    major, minor, patch = int(match.group(1)), int(match.group(2)), int(match.group(3))
    pre_raw = match.group(4)
    prerelease: tuple[str, ...] = ()
    if pre_raw is not None:
        idents = tuple(pre_raw.split("."))
        for ident in idents:
            if ident.isascii() and ident.isdigit() and len(ident) > 1 and ident[0] == "0":
                return None
        prerelease = idents
    return SemVer(
        major=major,
        minor=minor,
        patch=patch,
        prerelease=prerelease,
        build=match.group(5) or "",
    )


def _require_non_empty_str(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value.strip() or value != value.strip():
        raise ValueError(f"Expected non-empty trimmed string for {label}, got: {value!r}")
    return value


def _require_unique_str_list(value: Any, label: str) -> tuple[str, ...]:
    if not isinstance(value, list) or not value:
        raise ValueError(f"Expected non-empty list for {label}")
    items: list[str] = []
    seen: set[str] = set()
    for entry in value:
        item = _require_non_empty_str(entry, label)
        if item in seen:
            raise ValueError(f"Duplicate entry {item!r} in {label}")
        seen.add(item)
        items.append(item)
    return tuple(items)


def load_release_config(path: Path = DEFAULT_TARGETS_CONFIG) -> ReleaseConfig:
    """Load and validate release-targets.toml."""
    with path.open("rb") as stream:
        raw = tomllib.load(stream)

    package = raw.get("package")
    if not isinstance(package, dict):
        raise ValueError(f"Missing [package] table in {path}")
    package_name = _require_non_empty_str(package.get("name"), "[package].name")
    docs = _require_unique_str_list(package.get("docs"), "[package].docs")
    for doc in docs:
        if "/" in doc or "\\" in doc or doc in (".", ".."):
            raise ValueError(f"Documentation entry must be a root filename, got: {doc!r}")

    apt_section = raw.get("dependencies", {}).get("apt")
    if not isinstance(apt_section, dict):
        raise ValueError(f"Missing [dependencies.apt] table in {path}")
    apt_packages = _require_unique_str_list(
        apt_section.get("packages"), "[dependencies.apt].packages"
    )

    raw_targets = raw.get("targets")
    if not isinstance(raw_targets, list) or not raw_targets:
        raise ValueError(f"Expected non-empty [[targets]] list in {path}")

    targets: list[TargetSpec] = []
    seen_triples: set[str] = set()
    for index, entry in enumerate(raw_targets):
        if not isinstance(entry, dict):
            raise ValueError(f"[[targets]][{index}] must be a table in {path}")
        triple = _require_non_empty_str(entry.get("triple"), f"targets[{index}].triple")
        if triple in seen_triples:
            raise ValueError(f"Duplicate target triple {triple!r} in {path}")
        seen_triples.add(triple)

        runner = _require_non_empty_str(entry.get("runner"), f"targets[{index}].runner")
        archive_format = _require_non_empty_str(
            entry.get("archive_format"), f"targets[{index}].archive_format"
        )
        if archive_format not in VALID_FORMATS:
            raise ValueError(
                f"Unsupported archive_format {archive_format!r} for {triple} in {path}"
            )
        archive_layout = _require_non_empty_str(
            entry.get("archive_layout"), f"targets[{index}].archive_layout"
        )
        if archive_layout not in VALID_LAYOUTS:
            raise ValueError(
                f"Unsupported archive_layout {archive_layout!r} for {triple} in {path}"
            )
        binary = _require_non_empty_str(entry.get("binary"), f"targets[{index}].binary")
        if "/" in binary or "\\" in binary:
            raise ValueError(f"Binary name must be a filename, got: {binary!r}")

        macos_bundle = entry.get("macos_bundle", False)
        if not isinstance(macos_bundle, bool):
            raise ValueError(f"macos_bundle must be boolean for {triple} in {path}")

        raw_rustflags = entry.get("rustflags", [])
        if not isinstance(raw_rustflags, list) or not all(
            isinstance(flag, str) and flag.strip() and flag == flag.strip()
            for flag in raw_rustflags
        ):
            raise ValueError(f"rustflags must be a list of non-empty strings for {triple} in {path}")
        rustflags = tuple(raw_rustflags)

        spec = TargetSpec(
            triple=triple,
            runner=runner,
            archive_format=archive_format,
            archive_layout=archive_layout,
            binary=binary,
            macos_bundle=macos_bundle,
            rustflags=rustflags,
        )
        if spec.os_family == "windows":
            if spec.archive_format != "zip" or spec.binary != f"{package_name}.exe":
                raise ValueError(
                    f"Windows target {triple} must use zip format and {package_name}.exe"
                )
        else:
            if spec.archive_format != "tar.xz" or spec.binary != package_name:
                raise ValueError(
                    f"Unix target {triple} must use tar.xz format and {package_name}"
                )
        if spec.macos_bundle and spec.os_family != "macos":
            raise ValueError(f"macos_bundle=true is only valid for macOS targets: {triple}")
        targets.append(spec)

    desktop_test = raw.get("desktop_test")
    if not isinstance(desktop_test, dict):
        raise ValueError(f"Missing [desktop_test] table in {path}")
    default_desktop = _require_unique_str_list(
        desktop_test.get("default_targets"), "[desktop_test].default_targets"
    )
    optional_macos = _require_non_empty_str(
        desktop_test.get("optional_macos_target"), "[desktop_test].optional_macos_target"
    )
    for triple in (*default_desktop, optional_macos):
        if triple not in seen_triples:
            raise ValueError(f"[desktop_test] references unknown target {triple!r}")
    if optional_macos in default_desktop:
        raise ValueError(
            f"[desktop_test].optional_macos_target {optional_macos!r} is already in default_targets"
        )

    config = ReleaseConfig(
        package_name=package_name,
        docs=docs,
        apt_packages=apt_packages,
        default_desktop_test_targets=default_desktop,
        optional_macos_desktop_test_target=optional_macos,
        targets=tuple(targets),
    )
    # Validate derived filenames are duplicate-free up front.
    config.expected_release_assets()
    return config


def read_package_manifest(
    cargo_toml: Path = DEFAULT_CARGO_TOML,
    *,
    expected_name: str | None = None,
) -> PackageManifest:
    """Read and validate root package metadata and macOS bundle version sync."""
    with cargo_toml.open("rb") as stream:
        data = tomllib.load(stream)
    package = data.get("package")
    if not isinstance(package, dict):
        raise ValueError(f"Missing [package] table in {cargo_toml}")
    name = _require_non_empty_str(package.get("name"), "[package].name")
    if expected_name is not None and name != expected_name:
        raise ValueError(
            f"Cargo.toml package {name!r} does not match release-targets.toml {expected_name!r}"
        )
    version = _require_non_empty_str(package.get("version"), "[package].version")
    semver = parse_semver(version, allow_v_prefix=False)
    if semver is None:
        raise ValueError(f"Root [package].version is not valid bare SemVer: {version!r}")

    bundle_version = (
        package.get("metadata", {})
        .get("bundle", {})
        .get("bin", {})
        .get(name, {})
        .get("version")
    )
    if not isinstance(bundle_version, str) or bundle_version != version:
        raise ValueError(
            f"[package.metadata.bundle.bin.{name}].version ({bundle_version!r}) "
            f"must match [package].version ({version!r})"
        )
    return PackageManifest(
        name=name,
        version=version,
        semver=semver,
        bundle_version=bundle_version,
    )


def _changelog_heading_pattern(version: str) -> re.Pattern[str]:
    return re.compile(
        rf"^##[ \t]+(?:\[v?{re.escape(version)}\](?:\([^\n)]*\))?|v?{re.escape(version)})"
        r"(?:[ \t]*-[ \t]*([^\n]+?))?[ \t]*$",
        re.MULTILINE,
    )


def extract_changelog_section(
    changelog_path: Path, version: str
) -> ChangelogSection:
    """Extract the matching release section and title from CHANGELOG.md."""
    if not changelog_path.is_file():
        raise ValueError(f"CHANGELOG.md not found: {changelog_path}")
    text = changelog_path.read_text(encoding="utf-8")
    matches = list(_changelog_heading_pattern(version).finditer(text))
    if not matches:
        raise ValueError(f"CHANGELOG.md has no section for version {version}")
    if len(matches) > 1:
        raise ValueError(f"CHANGELOG.md has multiple sections for version {version}")

    match = matches[0]
    rest = text[match.end() :]
    next_heading = re.search(r"^##\s+", rest, re.MULTILINE)
    body = (rest[: next_heading.start()] if next_heading else rest).strip()
    if not body:
        raise ValueError(f"CHANGELOG.md section for {version} is empty.")
    date_raw = match.group(1).strip() if match.group(1) else None
    title = f"{version} - {date_raw}" if date_raw else version
    return ChangelogSection(version=version, date=date_raw, title=title, body=body)


def promote_changelog_text(
    changelog_path: Path, version: str, *, today: str | None = None
) -> str | None:
    """Promote `## Unreleased` into `## [<version>] - <date>`, or keep an existing section."""
    if not changelog_path.is_file():
        raise ValueError("Error: CHANGELOG.md not found.")
    text = changelog_path.read_text(encoding="utf-8")
    existing = _changelog_heading_pattern(version).search(text)
    if existing:
        extract_changelog_section(changelog_path, version)
        return None

    unreleased = re.search(r"^##\s+\[?Unreleased\]?\s*$", text, re.MULTILINE)
    if not unreleased:
        raise ValueError(
            f"Error: CHANGELOG.md must contain a '## Unreleased' or '## [{version}]' section."
        )
    after_unreleased = text[unreleased.end() :]
    next_section = re.search(r"^##\s+", after_unreleased, re.MULTILINE)
    section_end = unreleased.end() + next_section.start() if next_section else len(text)
    entries = text[unreleased.end() : section_end].strip()
    if not entries:
        raise ValueError(
            f"Error: '## Unreleased' in CHANGELOG.md has no entries for {version}; "
            "add user-visible release notes before running release preparation."
        )

    date_str = today or datetime.date.today().isoformat()
    prefix = text[: unreleased.start()]
    suffix = text[section_end:].lstrip("\n")
    updated = f"{prefix}## Unreleased\n\n## [{version}] - {date_str}\n\n{entries}\n"
    if suffix:
        updated += f"\n{suffix}"
    if not updated.endswith("\n"):
        updated += "\n"
    return updated


def sync_cargo_versions(cargo_path: Path, version: str, package_name: str = "ropy") -> str:
    """Update `[package].version` and `[package.metadata.bundle.bin.<package_name>].version`."""
    if "\n" in version or "\r" in version:
        raise ValueError("Error: release version must not contain newlines.")
    if not cargo_path.is_file():
        raise ValueError("Error: Cargo.toml not found.")

    text = cargo_path.read_text(encoding="utf-8")
    table_header = re.compile(r"^\s*\[")
    package_header = re.compile(r"^\s*\[package\]\s*(?:#.*)?$")
    bundle_header = re.compile(
        rf"^\s*\[package\.metadata\.bundle\.bin\.{re.escape(package_name)}\]\s*(?:#.*)?$"
    )
    version_line = re.compile(
        r"""^(\s*version\s*=\s*)(?:"(?:\\.|[^"\\])*"|'[^']*')(\s*(?:#.*)?\r?\n?)$"""
    )

    lines = text.splitlines(keepends=True)
    section: str | None = None
    package_tables = 0
    package_matches = 0
    bundle_tables = 0
    bundle_matches = 0
    replacement = json.dumps(version)

    for index, line in enumerate(lines):
        if package_header.match(line):
            package_tables += 1
            section = "package"
            continue
        if bundle_header.match(line):
            bundle_tables += 1
            section = "bundle"
            continue
        if table_header.match(line):
            section = None
            continue
        if section is not None:
            match = version_line.match(line)
            if match:
                lines[index] = f"{match.group(1)}{replacement}{match.group(2)}"
                if section == "package":
                    package_matches += 1
                else:
                    bundle_matches += 1

    if package_tables != 1 or package_matches != 1:
        raise ValueError(
            "Error: expected exactly one version entry in [package] in Cargo.toml "
            f"(found {package_tables} table(s), {package_matches} version entry/entries)."
        )
    if bundle_tables != 1 or bundle_matches != 1:
        raise ValueError(
            "Error: expected exactly one version entry in "
            f"[package.metadata.bundle.bin.{package_name}] in Cargo.toml "
            f"(found {bundle_tables} table(s), {bundle_matches} version entry/entries)."
        )

    updated = "".join(lines)
    try:
        parsed = tomllib.loads(updated)
    except tomllib.TOMLDecodeError as error:
        raise ValueError(f"Error: updated Cargo.toml is not valid TOML: {error}") from error

    package = parsed.get("package", {})
    actual_name = package.get("name")
    if actual_name != package_name:
        raise ValueError(
            f"Error: Cargo.toml [package].name ({actual_name!r}) does not match "
            f"release-targets.toml ({package_name!r})."
        )
    actual_package_version = package.get("version")
    if actual_package_version != version:
        raise ValueError("Error: failed to verify updated [package].version in Cargo.toml.")
    actual_bundle_version = (
        package.get("metadata", {})
        .get("bundle", {})
        .get("bin", {})
        .get(package_name, {})
        .get("version")
    )
    if actual_bundle_version != version:
        raise ValueError(
            f"Error: failed to verify updated [package.metadata.bundle.bin.{package_name}].version "
            "in Cargo.toml."
        )
    return updated


def sync_cargo_lockfile(cargo_path: Path, package_name: str = "ropy") -> None:
    """Refresh the package version entry in Cargo.lock without touching external dependencies."""
    command = [
        "cargo",
        "update",
        "--offline",
        "--package",
        package_name,
        "--manifest-path",
        str(cargo_path),
    ]
    try:
        result = subprocess.run(
            command,
            cwd=cargo_path.parent,
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError as error:
        raise RuntimeError(f"Error: failed to run cargo update: {error}") from error
    if result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit status {result.returncode}"
        raise RuntimeError(f"Error: cargo update failed while syncing Cargo.lock: {detail}")


def sha256_file(path: Path) -> str:
    """Return the lowercase hex SHA-256 digest of a file."""
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def format_checksum_line(digest: str, filename: str) -> str:
    """Format a standard SHA-256 checksum line."""
    normalized = digest.lower()
    if not SHA256_HEX_RE.fullmatch(normalized):
        raise ValueError(f"Invalid SHA-256 digest: {digest!r}")
    return f"{normalized}  {filename}\n"


def write_checksum_file(archive_path: Path) -> Path:
    """Write `<archive>.sha256` atomically and return its path."""
    digest = sha256_file(archive_path)
    checksum_path = archive_path.with_name(archive_path.name + ".sha256")
    atomic_write_text(checksum_path, format_checksum_line(digest, archive_path.name))
    return checksum_path


def parse_checksum_file(checksum_path: Path, expected_filename: str) -> str:
    """Parse and validate a single-line `.sha256` sidecar file."""
    if not checksum_path.is_file():
        raise ValueError(f"Missing checksum file: {checksum_path}")
    lines = [
        line.strip()
        for line in checksum_path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    if len(lines) != 1:
        raise ValueError(f"Expected one checksum line in {checksum_path}, found {len(lines)}")
    match = CHECKSUM_LINE_RE.fullmatch(lines[0])
    if not match:
        raise ValueError(f"Malformed checksum line in {checksum_path}: {lines[0]!r}")
    digest, filename = match.group(1).lower(), match.group(2)
    if filename != expected_filename:
        raise ValueError(
            f"Checksum filename mismatch in {checksum_path}: {filename!r} != {expected_filename!r}"
        )
    return digest


def verify_checksum_file(checksum_path: Path, archive_path: Path) -> str:
    """Verify that `<archive>.sha256` matches the recomputed SHA-256 of `<archive>`."""
    if not archive_path.is_file() or archive_path.stat().st_size == 0:
        raise ValueError(f"Missing or empty archive: {archive_path}")
    expected = parse_checksum_file(checksum_path, archive_path.name)
    actual = sha256_file(archive_path)
    if actual != expected:
        raise ValueError(
            f"Checksum mismatch for {archive_path.name}: expected {expected}, actual {actual}"
        )
    return actual


def atomic_write_text(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as stream:
            stream.write(content)
        tmp_path.replace(path)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


def write_github_outputs(output_path: Path, values: dict[str, str]) -> None:
    """Append key/value outputs to `$GITHUB_OUTPUT`, using heredoc delimiters when needed."""
    with output_path.open("a", encoding="utf-8") as stream:
        for key, value in values.items():
            if "\n" in value or "\r" in value:
                delimiter = f"ROPY_EOF_{hashlib.sha256(value.encode('utf-8')).hexdigest()[:16]}"
                stream.write(f"{key}<<{delimiter}\n{value}\n{delimiter}\n")
            else:
                stream.write(f"{key}={value}\n")


def git_rev_parse(rev: str, *, cwd: Path = REPO_ROOT) -> str:
    result = subprocess.run(
        ["git", "rev-parse", "--verify", rev],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise ValueError(f"Failed to resolve git revision {rev!r}: {result.stderr.strip()}")
    sha = result.stdout.strip()
    if not COMMIT_SHA_RE.fullmatch(sha):
        raise ValueError(f"Unexpected commit SHA for {rev!r}: {sha!r}")
    return sha


def verify_binary_architecture(binary_path: Path, target: str) -> None:
    """Verify the executable's binary header matches the target triple."""
    if not binary_path.is_file() or binary_path.stat().st_size == 0:
        raise ValueError(f"Missing or empty binary: {binary_path}")
    data = binary_path.read_bytes()

    if target in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
        if len(data) < 8:
            raise ValueError(f"Truncated Mach-O binary: {binary_path}")
        magic, cputype = struct.unpack_from("<II", data, 0)
        expected_cpu = (
            MACHO_CPU_ARM64 if target == "aarch64-apple-darwin" else MACHO_CPU_X86_64
        )
        if magic != MACHO_MAGIC_64_LE or cputype != expected_cpu:
            raise ValueError(
                f"Binary {binary_path} does not match Mach-O {target} "
                f"(magic=0x{magic:08x}, cputype=0x{cputype:08x})"
            )
        return

    if target in ("aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"):
        if len(data) < 20 or data[:4] != b"\x7fELF":
            raise ValueError(f"Binary {binary_path} is not an ELF executable")
        elf_class, elf_data = data[4], data[5]
        (e_machine,) = struct.unpack_from("<H", data, 18)
        expected_machine = (
            ELF_MACHINE_AARCH64 if target == "aarch64-unknown-linux-gnu" else ELF_MACHINE_X86_64
        )
        if elf_class != 2 or elf_data != 1 or e_machine != expected_machine:
            raise ValueError(
                f"Binary {binary_path} does not match ELF64 LE {target} "
                f"(class={elf_class}, data={elf_data}, machine=0x{e_machine:x})"
            )
        return

    if target == "x86_64-pc-windows-msvc":
        if len(data) < 0x40 or data[:2] != b"MZ":
            raise ValueError(f"Binary {binary_path} is not a Windows PE executable")
        (pe_offset,) = struct.unpack_from("<I", data, 0x3C)
        if pe_offset + 6 > len(data) or data[pe_offset : pe_offset + 4] != b"PE\x00\x00":
            raise ValueError(f"Binary {binary_path} has an invalid PE signature")
        (machine,) = struct.unpack_from("<H", data, pe_offset + 4)
        if machine != PE_MACHINE_AMD64:
            raise ValueError(
                f"Binary {binary_path} does not match PE AMD64 (machine=0x{machine:04x})"
            )
        return

    raise ValueError(f"Unsupported architecture verification target: {target!r}")


def inspect_dynamic_linkage(binary_path: Path, target: TargetSpec) -> str:
    """Inspect and return dynamic linkage output for CI diagnostics."""
    if target.os_family == "linux":
        result = subprocess.run(["ldd", str(binary_path)], capture_output=True, text=True)
        if result.returncode != 0:
            raise RuntimeError(f"ldd failed for {binary_path}: {result.stderr.strip()}")
        return result.stdout.strip()
    if target.os_family == "macos":
        result = subprocess.run(["otool", "-L", str(binary_path)], capture_output=True, text=True)
        if result.returncode != 0:
            raise RuntimeError(f"otool -L failed for {binary_path}: {result.stderr.strip()}")
        return result.stdout.strip()
    if target.os_family == "windows":
        for command in (
            ["dumpbin", "/nologo", "/dependents", str(binary_path)],
            ["llvm-objdump", "-p", str(binary_path)],
        ):
            if shutil.which(command[0]) is not None:
                result = subprocess.run(command, capture_output=True, text=True)
                if result.returncode == 0:
                    return result.stdout.strip()
        return "(no dumpbin/llvm-objdump available on PATH)"
    return ""


def verify_packed_relative_relocations(binary_path: Path, target: TargetSpec) -> None:
    """Reject Linux packages if a requested RELR linker flag was ignored."""
    if "link-arg=-Wl,-z,pack-relative-relocs" not in target.rustflags:
        return
    result = subprocess.run(
        ["readelf", "-dW", "-VW", str(binary_path)],
        capture_output=True,
        text=True,
        env={**os.environ, "LC_ALL": "C"},
        check=True,
    )
    if not all(f"({tag})" in result.stdout for tag in ("RELR", "RELRSZ", "RELRENT")):
        raise ValueError(f"Linux binary {binary_path.name} is missing DT_RELR relocations")
    if "Name: GLIBC_ABI_DT_RELR" not in result.stdout:
        raise ValueError(f"Linux binary {binary_path.name} is missing GLIBC_ABI_DT_RELR")


def read_pe_imported_dlls(binary_path: Path) -> tuple[str, ...]:
    """Return DLL names from a Windows PE32/PE32+ import directory."""
    data = binary_path.read_bytes()
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError(f"Binary {binary_path} is not a Windows PE executable")
    (pe_offset,) = struct.unpack_from("<I", data, 0x3C)
    if pe_offset + 24 > len(data) or data[pe_offset : pe_offset + 4] != b"PE\x00\x00":
        raise ValueError(f"Binary {binary_path} has an invalid PE signature")

    num_sections = struct.unpack_from("<H", data, pe_offset + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe_offset + 20)[0]
    opt_offset = pe_offset + 24
    if opt_offset + opt_size > len(data) or opt_size < 2:
        raise ValueError(f"Binary {binary_path} has a truncated PE optional header")

    opt_magic = struct.unpack_from("<H", data, opt_offset)[0]
    if opt_magic == 0x20B:  # PE32+
        data_dir_offset = opt_offset + 112
    elif opt_magic == 0x10B:  # PE32
        data_dir_offset = opt_offset + 96
    else:
        raise ValueError(f"Unsupported PE optional header magic 0x{opt_magic:04x} in {binary_path}")

    import_dir_entry = data_dir_offset + 8  # DataDirectory[1] = Import Table
    if import_dir_entry + 8 > opt_offset + opt_size:
        return ()
    import_rva, import_size = struct.unpack_from("<II", data, import_dir_entry)
    if import_rva == 0 or import_size == 0:
        return ()

    sections: list[tuple[int, int, int]] = []
    sec_offset = opt_offset + opt_size
    for index in range(num_sections):
        entry_off = sec_offset + index * 40
        if entry_off + 40 > len(data):
            raise ValueError(f"Truncated PE section table in {binary_path}")
        vsize, vaddr, rsize, rptr = struct.unpack_from("<IIII", data, entry_off + 8)
        sections.append((vaddr, max(vsize, rsize), rptr))

    def rva_to_offset(rva: int) -> int | None:
        for vaddr, span, rptr in sections:
            if vaddr <= rva < vaddr + span:
                offset = rptr + (rva - vaddr)
                if offset < len(data):
                    return offset
        return None

    table_off = rva_to_offset(import_rva)
    if table_off is None:
        raise ValueError(f"Could not map PE import table RVA 0x{import_rva:x} in {binary_path}")

    dlls: list[str] = []
    cursor = table_off
    while cursor + 20 <= len(data):
        orig_first, timestamp, forwarder, name_rva, first_thunk = struct.unpack_from(
            "<IIIII", data, cursor
        )
        if orig_first == 0 and timestamp == 0 and forwarder == 0 and name_rva == 0 and first_thunk == 0:
            break
        name_off = rva_to_offset(name_rva)
        if name_off is None:
            raise ValueError(f"Could not map PE imported DLL name RVA 0x{name_rva:x} in {binary_path}")
        end = data.find(b"\x00", name_off)
        if end == -1:
            raise ValueError(f"Unterminated PE imported DLL name in {binary_path}")
        dlls.append(data[name_off:end].decode("ascii", "replace"))
        cursor += 20
    return tuple(dlls)


def verify_static_msvc_crt(binary_path: Path, target: TargetSpec) -> None:
    """Reject dynamic MSVC/UCRT runtime DLL imports when `+crt-static` is required."""
    if target.os_family != "windows" or not target.requires_static_crt:
        return
    dlls = read_pe_imported_dlls(binary_path)
    forbidden_prefixes = (
        "vcruntime",
        "ucrtbase",
        "msvcp",
        "msvcr",
        "concrt",
        "api-ms-win-crt-",
    )
    dynamic_crt = [
        dll for dll in dlls if dll.lower().startswith(forbidden_prefixes)
    ]
    if dynamic_crt:
        raise ValueError(
            f"Windows binary {binary_path.name} dynamically links MSVC/UCRT DLLs "
            f"{dynamic_crt}; expected static CRT (-C target-feature=+crt-static)"
        )


def target_rustflags_env_var(target: str) -> str:
    return "CARGO_TARGET_" + target.upper().replace("-", "_") + "_RUSTFLAGS"


def build_release_binary(
    target: str,
    *,
    package_name: str = "ropy",
    rustflags: Sequence[str] = (),
    cwd: Path = REPO_ROOT,
) -> Path:
    """Build the locked release executable for `target` and return Cargo's reported path."""
    env = dict(os.environ)
    if rustflags:
        env_var = target_rustflags_env_var(target)
        existing = env.get(env_var, "").strip()
        extra = " ".join(rustflags)
        env[env_var] = f"{existing} {extra}".strip() if existing else extra
    build = subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--package",
            package_name,
            "--release",
            "--target",
            target,
            "--message-format=json",
        ],
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        check=False,
    )
    binary: Path | None = None
    for line in build.stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") == "compiler-message":
            print(message.get("message", {}).get("rendered", ""), file=sys.stderr, end="")
        if (
            message.get("reason") == "compiler-artifact"
            and message.get("target", {}).get("name") == package_name
            and message.get("executable")
        ):
            binary = Path(message["executable"])
    if build.returncode != 0:
        raise RuntimeError(f"cargo build failed for {target} with exit {build.returncode}")
    if binary is None or not binary.is_file():
        raise RuntimeError(f"Cargo did not report a built executable for {package_name} ({target})")
    return binary


def create_standalone_archive(
    target: TargetSpec,
    binary_path: Path,
    repo_root: Path,
    package_name: str,
    docs: Sequence[str],
    output_dir: Path,
) -> tuple[Path, Path]:
    """Create the standalone archive and its `.sha256` sidecar atomically."""
    output_dir.mkdir(parents=True, exist_ok=True)
    archive_name = target.standalone_archive(package_name)
    archive_path = output_dir / archive_name

    for doc in docs:
        doc_path = repo_root / doc
        if not doc_path.is_file():
            raise ValueError(f"Missing documentation file required in archive: {doc_path}")

    prefix = f"{package_name}-{target.triple}"
    fd, tmp_name = tempfile.mkstemp(dir=output_dir, prefix=f".{archive_name}.")
    os.close(fd)
    tmp_path = Path(tmp_name)

    try:
        if target.archive_format == "tar.xz":
            with lzma.open(tmp_path, mode="wb", preset=9, check=lzma.CHECK_CRC64) as xz_stream:
                with tarfile.open(
                    fileobj=xz_stream, mode="w", format=tarfile.GNU_FORMAT
                ) as tar:
                    if target.archive_layout == "nested":
                        dir_info = tarfile.TarInfo(name=prefix)
                        dir_info.type = tarfile.DIRTYPE
                        dir_info.mode = 0o755
                        dir_info.uid = 0
                        dir_info.gid = 0
                        dir_info.uname = ""
                        dir_info.gname = ""
                        tar.addfile(dir_info)

                    entries = [(target.binary, binary_path, 0o755)] + [
                        (doc, repo_root / doc, 0o644) for doc in sorted(docs)
                    ]
                    entries.sort(key=lambda item: item[0])
                    for member_name, source_path, mode in entries:
                        arcname = (
                            f"{prefix}/{member_name}"
                            if target.archive_layout == "nested"
                            else member_name
                        )
                        info = tar.gettarinfo(str(source_path), arcname=arcname)
                        if not info.isreg():
                            raise ValueError(f"Expected regular file for archive member: {source_path}")
                        info.mode = mode
                        info.uid = 0
                        info.gid = 0
                        info.uname = ""
                        info.gname = ""
                        with source_path.open("rb") as payload:
                            tar.addfile(info, payload)
        elif target.archive_format == "zip":
            entries = [(target.binary, binary_path)] + [
                (doc, repo_root / doc) for doc in sorted(docs)
            ]
            entries.sort(key=lambda item: item[0])
            with zipfile.ZipFile(
                tmp_path,
                mode="w",
                compression=zipfile.ZIP_DEFLATED,
                compresslevel=9,
            ) as zf:
                for member_name, source_path in entries:
                    if source_path.is_symlink() or not source_path.is_file():
                        raise ValueError(f"Expected regular file for ZIP member: {source_path}")
                    arcname = (
                        f"{prefix}/{member_name}"
                        if target.archive_layout == "nested"
                        else member_name
                    )
                    zf.write(source_path, arcname=arcname)
        else:
            raise ValueError(f"Unsupported archive format: {target.archive_format!r}")

        tmp_path.replace(archive_path)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise

    checksum_path = write_checksum_file(archive_path)
    return archive_path, checksum_path


def _check_archive_member_path(name: str, archive_path: Path) -> str:
    normalized = name.rstrip("/")
    parts = [part for part in normalized.split("/") if part]
    if not normalized or normalized.startswith("/") or ".." in parts:
        raise ValueError(f"Unsafe archive entry path {name!r} in {archive_path}")
    if any(part.startswith("._") or part == "__MACOSX" for part in parts):
        raise ValueError(f"Unexpected macOS metadata entry {name!r} in {archive_path}")
    return normalized


def verify_standalone_archive(
    archive_path: Path,
    target: TargetSpec,
    package_name: str,
    expected_docs: Sequence[str],
    *,
    expected_binary_sha256: str | None = None,
) -> str:
    """Verify standalone archive layout, modes, compression, safety and binary digest."""
    if not archive_path.is_file() or archive_path.stat().st_size == 0:
        raise ValueError(f"Missing or empty standalone archive: {archive_path}")

    prefix = f"{package_name}-{target.triple}"
    expected_members = {target.binary, *expected_docs}
    expected_paths = (
        {f"{prefix}/{name}" for name in expected_members}
        if target.archive_layout == "nested"
        else set(expected_members)
    )
    binary_arcname = (
        f"{prefix}/{target.binary}" if target.archive_layout == "nested" else target.binary
    )

    found_files: set[str] = set()
    binary_digest: str | None = None

    if target.archive_format == "tar.xz":
        with tarfile.open(archive_path, mode="r:xz") as tar:
            for member in tar.getmembers():
                normalized = _check_archive_member_path(member.name, archive_path)
                if not (member.isreg() or member.isdir()):
                    raise ValueError(
                        f"Unsupported tar entry type {member.type!r} for {member.name!r} in {archive_path}"
                    )
                if member.isdir():
                    if target.archive_layout == "nested" and normalized != prefix:
                        raise ValueError(
                            f"Unexpected directory {member.name!r} in {archive_path}"
                        )
                    if target.archive_layout == "flat":
                        raise ValueError(
                            f"Unexpected directory {member.name!r} in flat archive {archive_path}"
                        )
                    continue
                if normalized in found_files:
                    raise ValueError(f"Duplicate tar member {normalized!r} in {archive_path}")
                found_files.add(normalized)
                if normalized == binary_arcname:
                    if (member.mode & 0o777) != 0o755:
                        raise ValueError(
                            f"Executable {normalized!r} in {archive_path} must have mode 0755, "
                            f"got {oct(member.mode & 0o777)}"
                        )
                    extracted = tar.extractfile(member)
                    if extracted is None:
                        raise ValueError(f"Could not read {normalized!r} from {archive_path}")
                    binary_digest = hashlib.file_digest(extracted, "sha256").hexdigest()
    elif target.archive_format == "zip":
        with zipfile.ZipFile(archive_path, mode="r") as zf:
            for info in zf.infolist():
                normalized = _check_archive_member_path(info.filename, archive_path)
                unix_mode = info.external_attr >> 16
                if stat.S_ISLNK(unix_mode):
                    raise ValueError(f"Symlink entry {info.filename!r} rejected in {archive_path}")
                if info.is_dir():
                    if target.archive_layout == "flat":
                        raise ValueError(
                            f"Unexpected directory {info.filename!r} in flat ZIP {archive_path}"
                        )
                    continue
                if info.compress_type not in ALLOWED_ZIP_COMPRESSIONS:
                    raise ValueError(
                        f"Unsupported ZIP compression {info.compress_type} for {info.filename!r} "
                        f"in {archive_path}"
                    )
                if normalized in found_files:
                    raise ValueError(f"Duplicate ZIP member {normalized!r} in {archive_path}")
                found_files.add(normalized)
                if normalized == binary_arcname:
                    with zf.open(info, "r") as payload:
                        binary_digest = hashlib.file_digest(payload, "sha256").hexdigest()
    else:
        raise ValueError(f"Unsupported archive format: {target.archive_format!r}")

    if found_files != expected_paths:
        raise ValueError(
            f"Archive member mismatch in {archive_path.name}: "
            f"expected {sorted(expected_paths)}, found {sorted(found_files)}"
        )
    if binary_digest is None:
        raise ValueError(f"Missing executable {binary_arcname!r} in {archive_path}")
    if expected_binary_sha256 is not None and binary_digest != expected_binary_sha256:
        raise ValueError(
            f"Executable digest mismatch in {archive_path.name}: "
            f"expected {expected_binary_sha256}, actual {binary_digest}"
        )
    return binary_digest


def verify_macos_app_archive(
    archive_path: Path, *, expected_binary_sha256: str | None = None
) -> str:
    """Verify complete `Ropy.app` archive structure, safety and executable digest."""
    if not archive_path.is_file() or archive_path.stat().st_size == 0:
        raise ValueError(f"Missing or empty macOS app archive: {archive_path}")

    required_files = {
        "Ropy.app/Contents/Info.plist",
        "Ropy.app/Contents/MacOS/ropy",
        "Ropy.app/Contents/Resources/Assets.car",
    }
    found_files: set[str] = set()
    binary_digest: str | None = None

    with tarfile.open(archive_path, mode="r:xz") as tar:
        for member in tar.getmembers():
            normalized = _check_archive_member_path(member.name, archive_path)
            if not (member.isreg() or member.isdir()):
                raise ValueError(
                    f"Unsupported tar entry type {member.type!r} for {member.name!r} in {archive_path}"
                )
            if normalized != "Ropy.app" and not normalized.startswith("Ropy.app/"):
                raise ValueError(
                    f"Unexpected top-level entry {member.name!r} in {archive_path}"
                )
            if member.isdir():
                continue
            if normalized in found_files:
                raise ValueError(f"Duplicate tar member {normalized!r} in {archive_path}")
            found_files.add(normalized)
            if normalized == "Ropy.app/Contents/MacOS/ropy":
                if (member.mode & 0o111) != 0o111:
                    raise ValueError(
                        f"Bundled executable must be executable in {archive_path}, "
                        f"got {oct(member.mode & 0o777)}"
                    )
                extracted = tar.extractfile(member)
                if extracted is None:
                    raise ValueError(f"Could not read bundled executable in {archive_path}")
                binary_digest = hashlib.file_digest(extracted, "sha256").hexdigest()

    missing = required_files - found_files
    if missing:
        raise ValueError(
            f"Incomplete Ropy.app in {archive_path.name}; missing {sorted(missing)}"
        )
    if binary_digest is None:
        raise ValueError(f"Missing Ropy.app/Contents/MacOS/ropy in {archive_path}")
    if expected_binary_sha256 is not None and binary_digest != expected_binary_sha256:
        raise ValueError(
            f"Bundled executable digest mismatch in {archive_path.name}: "
            f"expected {expected_binary_sha256}, actual {binary_digest}"
        )
    return binary_digest


def verify_macos_dmg(dmg_path: Path, expected_binary_sha256: str) -> None:
    """Verify DMG integrity and confirm the mounted app contains the exact executable."""
    if not dmg_path.is_file() or dmg_path.stat().st_size == 0:
        raise ValueError(f"Missing or empty DMG: {dmg_path}")
    verify = subprocess.run(["hdiutil", "verify", str(dmg_path)], capture_output=True, text=True)
    if verify.returncode != 0:
        raise RuntimeError(f"hdiutil verify failed for {dmg_path}: {verify.stderr.strip()}")

    with tempfile.TemporaryDirectory(prefix="ropy-dmg-mount-") as mount_dir:
        attach = subprocess.run(
            [
                "hdiutil",
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                mount_dir,
                str(dmg_path),
            ],
            capture_output=True,
            text=True,
        )
        if attach.returncode != 0:
            raise RuntimeError(f"hdiutil attach failed for {dmg_path}: {attach.stderr.strip()}")
        try:
            mount = Path(mount_dir)
            for rel in (
                "Ropy.app/Contents/Info.plist",
                "Ropy.app/Contents/MacOS/ropy",
                "Ropy.app/Contents/Resources/Assets.car",
            ):
                if not (mount / rel).is_file():
                    raise ValueError(f"Mounted DMG {dmg_path.name} is missing {rel}")
            dmg_binary_sha = sha256_file(mount / "Ropy.app/Contents/MacOS/ropy")
            if dmg_binary_sha != expected_binary_sha256:
                raise ValueError(
                    f"DMG executable digest mismatch in {dmg_path.name}: "
                    f"expected {expected_binary_sha256}, actual {dmg_binary_sha}"
                )
        finally:
            subprocess.run(
                ["hdiutil", "detach", mount_dir, "-force"],
                capture_output=True,
                text=True,
                check=False,
            )


def package_target(
    config: ReleaseConfig,
    triple: str,
    output_dir: Path,
    *,
    repo_root: Path = REPO_ROOT,
    expected_revision: str | None = None,
    prebuilt_binary: Path | None = None,
    verify_dmg: bool = True,
    desktop_test_metadata: bool = False,
) -> Path:
    """Build, package and verify all release artifacts for one target triple."""
    target = config.target_by_triple(triple)
    revision = git_rev_parse("HEAD", cwd=repo_root)
    if expected_revision is not None and revision != expected_revision:
        raise ValueError(
            f"Checked-out revision {revision} does not match expected {expected_revision}"
        )

    binary_path = (
        prebuilt_binary
        if prebuilt_binary is not None
        else build_release_binary(
            target.triple,
            package_name=config.package_name,
            rustflags=target.rustflags,
            cwd=repo_root,
        )
    )
    verify_binary_architecture(binary_path, target.triple)
    verify_static_msvc_crt(binary_path, target)
    verify_packed_relative_relocations(binary_path, target)
    binary_sha = sha256_file(binary_path)
    linkage = inspect_dynamic_linkage(binary_path, target)
    if linkage:
        print(f"=== Dynamic linkage ({target.triple}) ===\n{linkage}")

    output_dir.mkdir(parents=True, exist_ok=True)
    archive_path, checksum_path = create_standalone_archive(
        target,
        binary_path,
        repo_root,
        config.package_name,
        config.docs,
        output_dir,
    )
    verify_standalone_archive(
        archive_path,
        target,
        config.package_name,
        config.docs,
        expected_binary_sha256=binary_sha,
    )
    verify_checksum_file(checksum_path, archive_path)

    if target.macos_bundle:
        bundle_script = repo_root / "scripts/build_macos_dmg.sh"
        result = subprocess.run(
            [
                "bash",
                str(bundle_script),
                "--binary-path",
                str(binary_path),
                "--output-dir",
                str(output_dir),
                target.triple,
            ],
            cwd=repo_root,
            check=False,
        )
        if result.returncode != 0:
            raise RuntimeError(
                f"build_macos_dmg.sh failed for {target.triple} with exit {result.returncode}"
            )
        app_archive_name = target.macos_app_archive(config.package_name)
        dmg_name = target.macos_dmg(config.package_name)
        assert app_archive_name is not None and dmg_name is not None
        app_archive = output_dir / app_archive_name
        app_checksum = output_dir / f"{app_archive_name}.sha256"
        dmg_path = output_dir / dmg_name
        verify_macos_app_archive(app_archive, expected_binary_sha256=binary_sha)
        verify_checksum_file(app_checksum, app_archive)
        if verify_dmg:
            verify_macos_dmg(dmg_path, binary_sha)
        elif not dmg_path.is_file() or dmg_path.stat().st_size == 0:
            raise ValueError(f"Missing or empty DMG: {dmg_path}")

    expected_files = set(target.output_files(config.package_name))
    actual_files = {
        item.name
        for item in output_dir.iterdir()
        if item.is_file() and not item.name.startswith(".")
    }
    if actual_files != expected_files:
        raise ValueError(
            f"Target {target.triple} output file mismatch: "
            f"expected {sorted(expected_files)}, found {sorted(actual_files)}"
        )

    files_meta = {
        name: {
            "size": (output_dir / name).stat().st_size,
            "sha256": sha256_file(output_dir / name),
        }
        for name in sorted(expected_files)
    }
    manifest_path = output_dir / f"{TARGET_MANIFEST_PREFIX}{target.triple}.json"
    atomic_write_text(
        manifest_path,
        json.dumps(
            {
                "schema_version": 1,
                "target": target.triple,
                "revision": revision,
                "binary_sha256": binary_sha,
                "files": files_meta,
            },
            indent=2,
        )
        + "\n",
    )

    if desktop_test_metadata:
        atomic_write_text(output_dir / "source-revision.txt", f"{revision}\n")
        if target.macos_bundle:
            dmg_name = target.macos_dmg(config.package_name)
            app_name = target.macos_app_archive(config.package_name)
            assert dmg_name is not None and app_name is not None
            atomic_write_text(
                output_dir / "SHA256SUMS",
                "".join(
                    format_checksum_line(files_meta[name]["sha256"], name)
                    for name in (dmg_name, app_name)
                ),
            )

    return manifest_path


def create_source_tarball(
    version: str,
    revision: str,
    output_dir: Path,
    *,
    package_name: str = "ropy",
    repo_root: Path = REPO_ROOT,
) -> tuple[Path, Path]:
    """Create a deterministic `source.tar.gz` from `revision` and its `.sha256` sidecar."""
    output_dir.mkdir(parents=True, exist_ok=True)
    archive_path = output_dir / "source.tar.gz"
    fd, tmp_name = tempfile.mkstemp(dir=output_dir, prefix=".source.tar.gz.")
    os.close(fd)
    tmp_path = Path(tmp_name)

    try:
        with subprocess.Popen(
            [
                "git",
                "archive",
                "--format=tar",
                f"--prefix={package_name}-{version}/",
                revision,
            ],
            cwd=repo_root,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as git_proc:
            assert git_proc.stdout is not None and git_proc.stderr is not None
            with tmp_path.open("wb") as raw_out:
                with gzip.GzipFile(
                    filename="", mode="wb", fileobj=raw_out, compresslevel=9, mtime=0
                ) as gz:
                    shutil.copyfileobj(git_proc.stdout, gz)
            stderr = git_proc.stderr.read().decode("utf-8", "replace").strip()
            returncode = git_proc.wait()
        if returncode != 0:
            raise RuntimeError(f"git archive failed for {revision}: {stderr}")
        if tmp_path.stat().st_size == 0:
            raise RuntimeError("git archive produced an empty source.tar.gz")
        tmp_path.replace(archive_path)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise

    checksum_path = write_checksum_file(archive_path)
    return archive_path, checksum_path


def build_release_manifest(
    config: ReleaseConfig,
    assets_dir: Path,
    repository: str,
    tag: str,
    body: str,
    *,
    prerelease: bool,
) -> dict[str, Any]:
    """Build per-release `latest.json` covering all required updater assets."""
    expected = config.expected_updater_assets()
    assets: list[dict[str, Any]] = []
    for name in expected:
        path = assets_dir / name
        if not path.is_file():
            raise ValueError(f"Missing updater asset: {name}")
        size = path.stat().st_size
        if size <= 0:
            raise ValueError(f"Empty updater asset: {name}")
        if name.endswith(".sha256"):
            archive_name = name.removesuffix(".sha256")
            verify_checksum_file(path, assets_dir / archive_name)
        assets.append(
            {
                "name": name,
                "browser_download_url": (
                    f"https://github.com/{repository}/releases/download/{tag}/{name}"
                ),
                "size": size,
            }
        )
    return {
        "tag_name": tag,
        "body": body,
        "draft": False,
        "prerelease": prerelease,
        "assets": assets,
    }


def verify_target_files(
    config: ReleaseConfig, target: TargetSpec, stage: Path, revision: str
) -> str:
    """Validate one target before upload and again after download."""
    manifest_name = f"{TARGET_MANIFEST_PREFIX}{target.triple}.json"
    manifest_path = stage / manifest_name
    if not manifest_path.is_file():
        raise ValueError(f"Missing target manifest: {manifest_path}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if manifest.get("target") != target.triple:
        raise ValueError(
            f"Target manifest mismatch in {manifest_path}: {manifest.get('target')!r}"
        )
    if manifest.get("revision") != revision:
        raise ValueError(
            f"Target {target.triple} revision mismatch: "
            f"expected {revision}, got {manifest.get('revision')!r}"
        )
    binary_sha = manifest.get("binary_sha256")
    if not isinstance(binary_sha, str) or not SHA256_HEX_RE.fullmatch(binary_sha):
        raise ValueError(f"Invalid binary_sha256 in {manifest_path}")

    expected_files = set(target.output_files(config.package_name))
    actual_entries = {
        entry.name
        for entry in stage.iterdir()
        if not entry.name.startswith(".") and entry.name != manifest_name
    }
    if actual_entries != expected_files:
        raise ValueError(
            f"Unexpected or missing staged files for {target.triple}: "
            f"expected {sorted(expected_files)}, found {sorted(actual_entries)}"
        )

    recorded_files = manifest.get("files")
    if not isinstance(recorded_files, dict) or set(recorded_files.keys()) != expected_files:
        raise ValueError(f"Target manifest file map mismatch in {manifest_path}")

    for name in sorted(expected_files):
        src = stage / name
        if not src.is_file() or src.stat().st_size == 0:
            raise ValueError(f"Missing or empty staged file: {src}")
        meta = recorded_files[name]
        actual_size = src.stat().st_size
        actual_sha = sha256_file(src)
        if meta.get("size") != actual_size or meta.get("sha256") != actual_sha:
            raise ValueError(
                f"Staged file {name} failed integrity check against {manifest_name}"
            )
    return binary_sha


def verify_workflow_bundle(
    config: ReleaseConfig, directory: Path, version: str, revision: str, checksum: str
) -> None:
    """Bind the downloaded bundle to the exact shared-workflow output."""
    manifest = directory / "manifest.json"
    if manifest.is_symlink() or {path.name for path in directory.iterdir()} != {
        "manifest.json", *config.target_triples
    }:
        raise ValueError("Unexpected workflow manifest or target set")
    data = manifest.read_bytes()
    if hashlib.sha256(data).hexdigest() != checksum:
        raise ValueError("Workflow manifest digest mismatch")
    # The shared collector preserves plan order, then sorts relative paths per target.
    files = []
    for target in config.targets:
        stage = directory / target.triple
        if stage.is_symlink():
            raise ValueError(f"Unexpected staged target link: {stage}")
        for path in sorted(stage.iterdir()):
            if path.is_symlink() or not path.is_file() or path.name.startswith("."):
                raise ValueError(f"Unexpected staged file: {path}")
            files.append({"path": path.relative_to(directory).as_posix(), "sha256": sha256_file(path)})
    if json.loads(data) != {"revision": revision, "version": version, "artifacts": files}:
        raise ValueError("Workflow manifest does not match the version, revision or target files")


def assemble_release(
    config: ReleaseConfig,
    targets_dir: Path,
    output_dir: Path,
    *,
    version: str,
    tag: str,
    repository: str,
    revision: str,
    prerelease: bool,
    dir_prefix: str = "",
    changelog_path: Path = DEFAULT_CHANGELOG,
    repo_root: Path = REPO_ROOT,
    metadata_output: Path | None = None,
    notes_output: Path | None = None,
    manifest_sha256: str | None = None,
) -> dict[str, Any]:
    """Verify separately staged target outputs and assemble all configured release assets."""
    if not targets_dir.is_dir():
        raise ValueError(f"Staged targets directory not found: {targets_dir}")
    if manifest_sha256 is not None:
        verify_workflow_bundle(config, targets_dir, version, revision, manifest_sha256)
    if output_dir.exists() and any(output_dir.iterdir()):
        raise ValueError(f"Assembly output directory must be empty: {output_dir}")
    output_dir.mkdir(parents=True, exist_ok=True)

    # Expect one subdirectory per configured target triple (reject missing or extra targets).
    expected_dirs = {f"{dir_prefix}{triple}" for triple in config.target_triples}
    found_dirs = {
        entry.name for entry in targets_dir.iterdir() if entry.is_dir() and not entry.name.startswith(".")
    }
    extra_top_files = [
        entry.name for entry in targets_dir.iterdir()
        if not entry.is_dir() and not entry.name.startswith(".")
        and not (manifest_sha256 is not None and entry.name == "manifest.json")
    ]
    if extra_top_files:
        raise ValueError(f"Unexpected top-level files in {targets_dir}: {sorted(extra_top_files)}")
    if found_dirs != expected_dirs:
        raise ValueError(
            f"Staged target directories mismatch: expected {sorted(expected_dirs)}, "
            f"found {sorted(found_dirs)}"
        )

    copied_names: set[str] = set()
    for target in config.targets:
        stage = targets_dir / f"{dir_prefix}{target.triple}"
        binary_sha = verify_target_files(config, target, stage, revision)
        for name in target.output_files(config.package_name):
            src = stage / name
            if name in copied_names:
                raise ValueError(f"Duplicate artifact filename across targets: {name}")
            copied_names.add(name)
            shutil.copy2(src, output_dir / name)

        standalone_name = target.standalone_archive(config.package_name)
        verify_standalone_archive(
            output_dir / standalone_name,
            target,
            config.package_name,
            config.docs,
            expected_binary_sha256=binary_sha,
        )
        verify_checksum_file(output_dir / f"{standalone_name}.sha256", output_dir / standalone_name)

        app_name = target.macos_app_archive(config.package_name)
        if app_name is not None:
            verify_macos_app_archive(output_dir / app_name, expected_binary_sha256=binary_sha)
            verify_checksum_file(output_dir / f"{app_name}.sha256", output_dir / app_name)

    # Generate source.tar.gz and its sidecar from the exact git revision.
    create_source_tarball(
        version, revision, output_dir, package_name=config.package_name, repo_root=repo_root
    )

    # Generate unified sha256.sum covering the standalone archives and source.tar.gz.
    sum_lines = [
        format_checksum_line(sha256_file(output_dir / name), name)
        for name in config.expected_checksum_sum_members()
    ]
    atomic_write_text(output_dir / "sha256.sum", "".join(sum_lines))

    # Extract release notes and write per-release latest.json.
    section = extract_changelog_section(changelog_path, version)
    manifest_payload = build_release_manifest(
        config,
        output_dir,
        repository,
        tag,
        section.body,
        prerelease=prerelease,
    )
    atomic_write_text(
        output_dir / "latest.json",
        json.dumps(manifest_payload, ensure_ascii=False, indent=2) + "\n",
    )

    # Record package sizes via scripts/bench.py.
    scripts_dir = str(Path(__file__).resolve().parent)
    if scripts_dir not in sys.path:
        sys.path.insert(0, scripts_dir)
    import bench  # noqa: PLC0415

    sizes_payload = bench.release_sizes(
        output_dir, version, targets=config.target_triples
    )
    atomic_write_text(
        output_dir / "bench-sizes.json",
        json.dumps(sizes_payload, indent=2) + "\n",
    )

    # Final completeness assertion: exact expected files from config, zero extras, all non-empty.
    expected_all = set(config.expected_release_assets())
    actual_all = {
        entry.name
        for entry in output_dir.iterdir()
        if entry.is_file() and not entry.name.startswith(".")
    }
    if actual_all != expected_all:
        raise ValueError(
            f"Assembled release asset mismatch: expected {sorted(expected_all)}, "
            f"found {sorted(actual_all)}"
        )

    assets_record: dict[str, dict[str, Any]] = {}
    for name in sorted(expected_all):
        path = output_dir / name
        size = path.stat().st_size
        if size <= 0:
            raise ValueError(f"Empty assembled release asset: {name}")
        assets_record[name] = {"size": size, "sha256": sha256_file(path)}

    metadata = {
        "schema_version": 1,
        "tag": tag,
        "version": version,
        "revision": revision,
        "title": section.title,
        "prerelease": prerelease,
        "assets": assets_record,
    }
    if notes_output is not None:
        atomic_write_text(notes_output, section.body + "\n")
    if metadata_output is not None:
        atomic_write_text(metadata_output, json.dumps(metadata, indent=2) + "\n")
    return metadata


def _normalize_body(text: str | None) -> str:
    return (text or "").replace("\r\n", "\n").strip()


def _default_command_runner(cmd: Sequence[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def _gh_json(
    cmd: Sequence[str], runner: Callable[[Sequence[str]], subprocess.CompletedProcess[str]]
) -> Any:
    result = runner(cmd)
    if result.returncode != 0:
        raise RuntimeError(f"Command failed ({result.returncode}): {' '.join(cmd)}\n{result.stderr.strip()}")
    return json.loads(result.stdout)


def _list_all_releases(
    repository: str, runner: Callable[[Sequence[str]], subprocess.CompletedProcess[str]]
) -> list[dict[str, Any]]:
    pages = _gh_json(
        ["gh", "api", "--paginate", "--slurp", f"repos/{repository}/releases?per_page=100"],
        runner,
    )
    if not isinstance(pages, list):
        raise ValueError("Unexpected GitHub releases payload")
    releases: list[dict[str, Any]] = []
    for page in pages:
        if isinstance(page, list):
            releases.extend(item for item in page if isinstance(item, dict))
        elif isinstance(page, dict):
            releases.append(page)
    return releases


def _validate_remote_assets(
    remote_assets: Any,
    local_assets: dict[str, dict[str, Any]],
    *,
    require_complete: bool,
) -> set[str]:
    if not isinstance(remote_assets, list):
        raise ValueError("Remote release assets field must be a list")
    verified: set[str] = set()
    for asset in remote_assets:
        if not isinstance(asset, dict):
            raise ValueError(f"Invalid remote asset entry: {asset!r}")
        name = asset.get("name")
        if not isinstance(name, str) or name not in local_assets:
            raise ValueError(f"Unexpected remote asset on draft release: {name!r}")
        if name in verified:
            raise ValueError(f"Duplicate remote asset on draft release: {name!r}")
        state = asset.get("state")
        if state != "uploaded":
            raise ValueError(
                f"Remote asset {name!r} is not cleanly uploaded (state={state!r}); stop and inspect"
            )
        expected = local_assets[name]
        if asset.get("size") != expected["size"]:
            raise ValueError(
                f"Remote asset size mismatch for {name!r}: "
                f"remote={asset.get('size')}, local={expected['size']}"
            )
        digest = asset.get("digest") or ""
        match = SHA256_DIGEST_RE.fullmatch(digest)
        if not match or match.group(1) != expected["sha256"]:
            raise ValueError(
                f"Remote asset digest mismatch for {name!r}: "
                f"remote={digest!r}, local=sha256:{expected['sha256']}"
            )
        verified.add(name)

    if require_complete and verified != set(local_assets.keys()):
        missing = sorted(set(local_assets.keys()) - verified)
        raise ValueError(f"Remote draft is still missing verified assets: {missing}")
    return verified


def _find_matching_draft(
    releases: Sequence[dict[str, Any]], tag: str
) -> dict[str, Any] | None:
    matching = [rel for rel in releases if rel.get("tag_name") == tag]
    published = [rel for rel in matching if not rel.get("draft")]
    if published:
        raise ValueError(
            f"Published release already exists for tag {tag!r} (id={published[0].get('id')}); "
            "refusing to modify published release"
        )
    drafts = [rel for rel in matching if rel.get("draft")]
    if len(drafts) > 1:
        ids = [rel.get("id") for rel in drafts]
        raise ValueError(
            f"Multiple draft releases exist for tag {tag!r} (ids={ids}); resolve manually"
        )
    return drafts[0] if drafts else None


def _wait_for_created_draft(
    repository: str,
    tag: str,
    runner: Callable[[Sequence[str]], subprocess.CompletedProcess[str]],
    *,
    retry_delays: Sequence[float] = DRAFT_LOOKUP_RETRY_DELAYS,
    sleep: Callable[[float], None] = time.sleep,
) -> dict[str, Any]:
    """Wait for a freshly created draft release to appear in GitHub's list API."""
    attempts = 1 + len(retry_delays)
    for index in range(attempts):
        draft = _find_matching_draft(_list_all_releases(repository, runner), tag)
        if draft is not None:
            return draft
        if index < len(retry_delays):
            sleep(retry_delays[index])
    raise RuntimeError(
        f"Expected one draft release after creation for {tag!r}, "
        f"found 0 after {attempts} attempts"
    )


def publish_release(
    config: ReleaseConfig,
    assets_dir: Path,
    metadata_path: Path,
    notes_file: Path,
    *,
    repository: str,
    tag: str,
    revision: str,
    title: str,
    prerelease: bool,
    repo_root: Path = REPO_ROOT,
    verify_git_tag: bool = True,
    runner: Callable[[Sequence[str]], subprocess.CompletedProcess[str]] = _default_command_runner,
    draft_lookup_delays: Sequence[float] = DRAFT_LOOKUP_RETRY_DELAYS,
    sleep: Callable[[float], None] = time.sleep,
) -> int:
    """Create or safely resume a draft release, verify remote digests, then publish by ID."""
    if verify_git_tag:
        resolved = git_rev_parse(f"refs/tags/{tag}^{{commit}}", cwd=repo_root)
        if resolved != revision:
            raise ValueError(
                f"Git tag {tag!r} points to {resolved}, expected {revision}"
            )

    metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    if (
        metadata.get("tag") != tag
        or metadata.get("revision") != revision
        or metadata.get("title") != title
        or bool(metadata.get("prerelease")) != prerelease
    ):
        raise ValueError("Assembly metadata does not match publish parameters")

    expected_names = set(config.expected_release_assets())
    actual_names = {
        entry.name
        for entry in assets_dir.iterdir()
        if entry.is_file() and not entry.name.startswith(".")
    }
    if actual_names != expected_names:
        raise ValueError(
            f"Publish assets mismatch: expected {sorted(expected_names)}, "
            f"found {sorted(actual_names)}"
        )

    recorded_assets = metadata.get("assets")
    if not isinstance(recorded_assets, dict) or set(recorded_assets.keys()) != expected_names:
        raise ValueError("Assembly metadata asset inventory does not match expected release set")

    local_assets: dict[str, dict[str, Any]] = {}
    for name in sorted(expected_names):
        path = assets_dir / name
        size = path.stat().st_size
        digest = sha256_file(path)
        if size <= 0 or recorded_assets[name] != {"size": size, "sha256": digest}:
            raise ValueError(f"Local asset {name!r} failed pre-upload verification")
        local_assets[name] = {"size": size, "sha256": digest}

    expected_body = _normalize_body(notes_file.read_text(encoding="utf-8"))
    if not expected_body:
        raise ValueError(f"Release notes file is empty: {notes_file}")

    draft = _find_matching_draft(_list_all_releases(repository, runner), tag)
    if draft is None:
        create_cmd = [
            "gh",
            "release",
            "create",
            tag,
            "--repo",
            repository,
            "--verify-tag",
            "--target",
            revision,
            "--draft",
            "--title",
            title,
            "--notes-file",
            str(notes_file),
        ]
        if prerelease:
            create_cmd.append("--prerelease")
        create_result = runner(create_cmd)
        if create_result.returncode != 0:
            raise RuntimeError(
                f"Failed to create draft release for {tag!r}: {create_result.stderr.strip()}"
            )
        draft = _wait_for_created_draft(
            repository,
            tag,
            runner,
            retry_delays=draft_lookup_delays,
            sleep=sleep,
        )

    release_id = draft.get("id")
    if not isinstance(release_id, int) or isinstance(release_id, bool):
        raise ValueError(f"Invalid draft release id: {release_id!r}")
    if draft.get("target_commitish") != revision:
        raise ValueError(
            f"Draft release {release_id} target_commitish {draft.get('target_commitish')!r} "
            f"does not match expected commit {revision!r}"
        )
    if bool(draft.get("prerelease")) != prerelease:
        raise ValueError(
            f"Draft release {release_id} prerelease={draft.get('prerelease')!r} "
            f"does not match expected {prerelease!r}"
        )
    if draft.get("name") != title:
        raise ValueError(
            f"Draft release {release_id} title {draft.get('name')!r} "
            f"does not match expected {title!r}"
        )
    if _normalize_body(draft.get("body")) != expected_body:
        raise ValueError(
            f"Draft release {release_id} body does not match expected release notes"
        )

    existing_verified = _validate_remote_assets(
        draft.get("assets", []), local_assets, require_complete=False
    )
    missing_names = [name for name in sorted(expected_names) if name not in existing_verified]
    for name in missing_names:
        upload_url = (
            f"https://uploads.github.com/repos/{repository}/releases/{release_id}"
            f"/assets?name={quote(name, safe='')}"
        )
        upload_result = runner(
            [
                "gh",
                "api",
                "--method",
                "POST",
                upload_url,
                "-H",
                "Content-Type: application/octet-stream",
                "--input",
                str(assets_dir / name),
            ]
        )
        if upload_result.returncode != 0:
            raise RuntimeError(
                f"Failed to upload {name!r} to draft {release_id}: {upload_result.stderr.strip()}"
            )

    # Re-fetch draft by numeric ID and verify every remote asset before publishing.
    refreshed = _gh_json(["gh", "api", f"repos/{repository}/releases/{release_id}"], runner)
    if (
        not isinstance(refreshed, dict)
        or not refreshed.get("draft")
        or refreshed.get("tag_name") != tag
        or refreshed.get("target_commitish") != revision
        or bool(refreshed.get("prerelease")) != prerelease
    ):
        raise ValueError(f"Draft release {release_id} state changed unexpectedly before publish")
    _validate_remote_assets(refreshed.get("assets", []), local_assets, require_complete=True)

    patch_result = runner(
        [
            "gh",
            "api",
            "--method",
            "PATCH",
            f"repos/{repository}/releases/{release_id}",
            "-F",
            "draft=false",
            "-F",
            f"prerelease={'true' if prerelease else 'false'}",
        ]
    )
    if patch_result.returncode != 0:
        raise RuntimeError(
            f"Failed to publish draft release {release_id}: {patch_result.stderr.strip()}"
        )
    return release_id


def check_release_context(repo: Path, version: str) -> str:
    revision = git_rev_parse("HEAD", cwd=repo)
    if revision != os.environ["RELEASE_REVISION"] or version != os.environ["RELEASE_VERSION"]:
        raise ValueError("Release version or revision does not match this checkout")
    return revision


def prepare_builder(config: ReleaseConfig, target: TargetSpec) -> None:
    """Provision the native hosted runner, never a contributor's machine."""
    if os.environ.get("GITHUB_ACTIONS") != "true":
        return
    subprocess.run(["rustup", "show", "active-toolchain"], check=True)
    subprocess.run(["rustup", "target", "add", target.triple], check=True)
    if target.os_family == "linux":
        subprocess.run(["sudo", "apt-get", "update"], check=True)
        subprocess.run(["sudo", "apt-get", "install", "-y", "--no-remove", "--", *config.apt_packages], check=True)
    if target.macos_bundle:
        if not shutil.which("xz"):
            subprocess.run(["brew", "install", "xz"], check=True)
        subprocess.run(["cargo", "install", "cargo-bundle", "--version", "0.12.0", "--locked"], check=True)


def cmd_target_task(args: argparse.Namespace) -> int:
    """Pass Cargo's reported executable between the three isolated mise invocations."""
    repo = args.repo_root.resolve()
    config = load_release_config(repo / "release-targets.toml")
    manifest = read_package_manifest(repo / "Cargo.toml", expected_name=config.package_name)
    revision = check_release_context(repo, manifest.version)
    target = config.target_by_triple(os.environ["RELEASE_TARGET"])
    stage = Path(os.environ["RELEASE_DIR"])
    record = repo / "target" / "release-build" / f"{target.triple}.json"
    if args.command == "build":
        record.unlink(missing_ok=True)
        prepare_builder(config, target)
        binary = build_release_binary(
            target.triple, package_name=config.package_name, rustflags=target.rustflags, cwd=repo
        )
        atomic_write_text(record, json.dumps({
            "revision": revision, "binary": str(binary), "sha256": sha256_file(binary),
        }))
    elif args.command == "package-staged":
        built = json.loads(record.read_bytes())
        binary = Path(built["binary"])
        if built["revision"] != revision or built["sha256"] != sha256_file(binary):
            raise ValueError("Release binary changed after the build")
        package_target(
            config, target.triple, stage, repo_root=repo,
            expected_revision=revision, prebuilt_binary=binary,
        )
    elif args.command == "verify":
        verify_target_files(config, target, stage, revision)
    return 0


def cmd_plan(args: argparse.Namespace) -> int:
    config = load_release_config(args.targets_config)
    repo_root = args.repo_root.resolve()
    for doc in config.docs:
        if not (repo_root / doc).is_file():
            raise ValueError(f"Configured documentation file is missing: {repo_root / doc}")
    manifest = read_package_manifest(args.cargo_toml, expected_name=config.package_name)
    release_tag = f"v{manifest.version}"

    outputs: dict[str, str] = {
        "version": manifest.version,
        "prerelease": "true" if manifest.semver.prerelease else "false",
    }

    if args.mode == "mise":
        check_release_context(repo_root, manifest.version)
        targets = [{"runner": target.runner, "target": target.triple} for target in config.targets]
        atomic_write_text(Path(os.environ["RELEASE_PLAN"]), json.dumps(targets))
        return 0
    if args.mode == "pr":
        matrix = config.build_matrix()
        plan_payload = {
            "mode": "pr",
            "package": manifest.name,
            "version": manifest.version,
            "prerelease": bool(manifest.semver.prerelease),
            "targets": list(config.target_triples),
            "expected_release_assets": list(config.expected_release_assets()),
            "expected_updater_assets": list(config.expected_updater_assets()),
            "matrix": matrix,
        }
        outputs["matrix"] = json.dumps(matrix, separators=(",", ":"))
    elif args.mode == "desktop-test":
        revision = git_rev_parse("HEAD", cwd=repo_root)
        outputs["revision"] = revision
        if args.full:
            section = extract_changelog_section(args.changelog, manifest.version)
            triples = list(config.target_triples)
            outputs["title"] = section.title
            outputs["tag"] = release_tag
        else:
            triples = list(config.default_desktop_test_targets)
            if args.include_macos_arm64:
                triples.append(config.optional_macos_desktop_test_target)
        matrix = config.build_matrix(triples)
        outputs["matrix"] = json.dumps(matrix, separators=(",", ":"))
        plan_payload = {
            "mode": "desktop-test",
            "full": bool(args.full),
            "revision": revision,
            "version": manifest.version,
            "targets": triples,
            "matrix": matrix,
        }
    elif args.mode == "tag":
        tag = args.tag
        if not tag:
            raise ValueError("--tag is required in tag mode")
        if tag != release_tag:
            raise ValueError(
                f"Release tag {tag!r} does not match Cargo.toml version {manifest.version!r}; "
                f"expected {release_tag!r}"
            )
        revision = git_rev_parse(f"refs/tags/{tag}^{{commit}}", cwd=repo_root)
        if args.expected_sha and revision != args.expected_sha:
            raise ValueError(
                f"Resolved tag commit {revision} does not match expected SHA {args.expected_sha}"
            )
        section = extract_changelog_section(args.changelog, manifest.version)
        matrix = config.build_matrix()
        outputs.update(
            {
                "tag": tag,
                "revision": revision,
                "title": section.title,
                "matrix": json.dumps(matrix, separators=(",", ":")),
            }
        )
        plan_payload = {
            "mode": "tag",
            "tag": tag,
            "version": manifest.version,
            "revision": revision,
            "title": section.title,
            "prerelease": bool(manifest.semver.prerelease),
            "targets": list(config.target_triples),
            "expected_release_assets": list(config.expected_release_assets()),
            "matrix": matrix,
        }
    else:
        raise ValueError(f"Unsupported plan mode: {args.mode!r}")

    if args.github_output is not None:
        write_github_outputs(args.github_output, outputs)
    print(json.dumps(plan_payload, indent=2))
    return 0


def cmd_prepare(args: argparse.Namespace) -> int:
    if parse_semver(args.version, allow_v_prefix=False) is None:
        raise ValueError(f"Error: release version must be valid bare SemVer: {args.version!r}")
    config = load_release_config(args.targets_config)
    lockfile = args.cargo_toml.parent / "Cargo.lock"
    if not args.skip_lockfile and not lockfile.is_file():
        raise ValueError(f"Error: Cargo.lock not found: {lockfile}")

    updated_changelog = promote_changelog_text(args.changelog, args.version)
    updated_cargo = sync_cargo_versions(
        args.cargo_toml, args.version, package_name=config.package_name
    )

    original_cargo = args.cargo_toml.read_text(encoding="utf-8")
    original_changelog = (
        args.changelog.read_text(encoding="utf-8") if updated_changelog is not None else None
    )
    original_lockfile = lockfile.read_bytes() if not args.skip_lockfile else None

    try:
        atomic_write_text(args.cargo_toml, updated_cargo)
        if updated_changelog is not None:
            atomic_write_text(args.changelog, updated_changelog)
        if not args.skip_lockfile:
            sync_cargo_lockfile(args.cargo_toml, package_name=config.package_name)
        read_package_manifest(args.cargo_toml, expected_name=config.package_name)
        extract_changelog_section(args.changelog, args.version)
    except BaseException:
        atomic_write_text(args.cargo_toml, original_cargo)
        if original_changelog is not None:
            atomic_write_text(args.changelog, original_changelog)
        if original_lockfile is not None:
            lockfile.write_bytes(original_lockfile)
        raise

    updated_files = ["Cargo.toml"]
    if not args.skip_lockfile:
        updated_files.append("Cargo.lock")
    if updated_changelog is not None:
        updated_files.append("CHANGELOG.md")
    print(f"Prepared release {args.version}: {', '.join(updated_files)}")
    return 0


def cmd_package(args: argparse.Namespace) -> int:
    config = load_release_config(args.targets_config)
    manifest_path = package_target(
        config,
        args.target,
        args.output_dir,
        repo_root=args.repo_root.resolve(),
        expected_revision=args.expected_revision,
        prebuilt_binary=args.binary_path,
        verify_dmg=not args.skip_dmg_verify,
        desktop_test_metadata=args.desktop_test_metadata,
    )
    print(f"Packaged {args.target}: {manifest_path}")
    return 0


def cmd_assemble(args: argparse.Namespace) -> int:
    config = load_release_config(args.targets_config)
    prerelease = args.prerelease.lower() == "true"
    metadata = assemble_release(
        config,
        args.targets_dir,
        args.output_dir,
        version=args.version,
        tag=args.tag,
        repository=args.repository,
        revision=args.revision,
        prerelease=prerelease,
        dir_prefix=args.dir_prefix,
        changelog_path=args.changelog,
        repo_root=args.repo_root.resolve(),
        metadata_output=args.metadata_output,
        notes_output=args.notes_output,
        manifest_sha256=args.manifest_sha256,
    )
    print(
        f"Assembled {len(metadata['assets'])} release assets for {metadata['tag']} "
        f"({metadata['revision'][:12]})"
    )
    return 0


def cmd_publish(args: argparse.Namespace) -> int:
    config = load_release_config(args.targets_config)
    prerelease = args.prerelease.lower() == "true"
    release_id = publish_release(
        config,
        args.assets_dir,
        args.metadata,
        args.notes_file,
        repository=args.repository,
        tag=args.tag,
        revision=args.revision,
        title=args.title,
        prerelease=prerelease,
        repo_root=args.repo_root.resolve(),
    )
    print(f"Published GitHub Release {args.tag} (id={release_id})")
    return 0


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    plan_parser = subparsers.add_parser("plan", help="Validate config and emit build matrix")
    plan_parser.add_argument("--mode", choices=("pr", "tag", "desktop-test", "mise"), required=True)
    plan_parser.add_argument("--tag")
    plan_parser.add_argument("--expected-sha")
    plan_parser.add_argument("--include-macos-arm64", action="store_true")
    plan_parser.add_argument("--full", action="store_true")
    plan_parser.add_argument("--targets-config", type=Path, default=DEFAULT_TARGETS_CONFIG)
    plan_parser.add_argument("--cargo-toml", type=Path, default=DEFAULT_CARGO_TOML)
    plan_parser.add_argument("--changelog", type=Path, default=DEFAULT_CHANGELOG)
    plan_parser.add_argument("--repo-root", type=Path, default=REPO_ROOT)
    plan_parser.add_argument("--github-output", type=Path)

    prepare_parser = subparsers.add_parser(
        "prepare", help="Update Cargo.toml, Cargo.lock and CHANGELOG.md for a release version"
    )
    prepare_parser.add_argument("--version", required=True)
    prepare_parser.add_argument(
        "--skip-lockfile",
        action="store_true",
        help="Skip refreshing Cargo.lock via cargo update (for manifest-only fixtures)",
    )
    prepare_parser.add_argument("--targets-config", type=Path, default=DEFAULT_TARGETS_CONFIG)
    prepare_parser.add_argument("--cargo-toml", type=Path, default=DEFAULT_CARGO_TOML)
    prepare_parser.add_argument("--changelog", type=Path, default=DEFAULT_CHANGELOG)

    for command in ("build", "package-staged", "verify"):
        task = subparsers.add_parser(command, help=f"Run the {command} task for RELEASE_TARGET")
        task.add_argument("--repo-root", type=Path, default=REPO_ROOT)

    package_parser = subparsers.add_parser(
        "package", help="Build, archive and verify artifacts for one target"
    )
    package_parser.add_argument("--target", required=True)
    package_parser.add_argument("--output-dir", type=Path, required=True)
    package_parser.add_argument("--expected-revision")
    package_parser.add_argument("--binary-path", type=Path)
    package_parser.add_argument("--skip-dmg-verify", action="store_true")
    package_parser.add_argument("--desktop-test-metadata", action="store_true")
    package_parser.add_argument("--targets-config", type=Path, default=DEFAULT_TARGETS_CONFIG)
    package_parser.add_argument("--repo-root", type=Path, default=REPO_ROOT)

    assemble_parser = subparsers.add_parser(
        "assemble", help="Verify staged targets and assemble all configured release assets"
    )
    assemble_parser.add_argument("--targets-dir", type=Path, required=True)
    assemble_parser.add_argument("--output-dir", type=Path, required=True)
    assemble_parser.add_argument("--version", required=True)
    assemble_parser.add_argument("--tag", required=True)
    assemble_parser.add_argument("--repository", required=True)
    assemble_parser.add_argument("--revision", required=True)
    assemble_parser.add_argument("--prerelease", choices=("true", "false"), required=True)
    assemble_parser.add_argument("--dir-prefix", default="")
    assemble_parser.add_argument("--manifest-sha256")
    assemble_parser.add_argument("--metadata-output", type=Path)
    assemble_parser.add_argument("--notes-output", type=Path)
    assemble_parser.add_argument("--targets-config", type=Path, default=DEFAULT_TARGETS_CONFIG)
    assemble_parser.add_argument("--changelog", type=Path, default=DEFAULT_CHANGELOG)
    assemble_parser.add_argument("--repo-root", type=Path, default=REPO_ROOT)

    publish_parser = subparsers.add_parser(
        "publish", help="Create or resume draft GitHub Release, verify digests, and publish"
    )
    publish_parser.add_argument("--assets-dir", type=Path, required=True)
    publish_parser.add_argument("--metadata", type=Path, required=True)
    publish_parser.add_argument("--notes-file", type=Path, required=True)
    publish_parser.add_argument("--repository", required=True)
    publish_parser.add_argument("--tag", required=True)
    publish_parser.add_argument("--revision", required=True)
    publish_parser.add_argument("--title", required=True)
    publish_parser.add_argument("--prerelease", choices=("true", "false"), required=True)
    publish_parser.add_argument("--targets-config", type=Path, default=DEFAULT_TARGETS_CONFIG)
    publish_parser.add_argument("--repo-root", type=Path, default=REPO_ROOT)

    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.command == "plan":
            return cmd_plan(args)
        if args.command == "prepare":
            return cmd_prepare(args)
        if args.command in ("build", "package-staged", "verify"):
            return cmd_target_task(args)
        if args.command == "package":
            return cmd_package(args)
        if args.command == "assemble":
            return cmd_assemble(args)
        if args.command == "publish":
            return cmd_publish(args)
    except Exception as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
