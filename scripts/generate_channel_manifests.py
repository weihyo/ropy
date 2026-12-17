"""Generate static update channel manifests for GitHub Pages from GitHub Releases."""

from __future__ import annotations

import argparse
from collections.abc import Sequence
from dataclasses import dataclass
import json
from pathlib import Path
import re
import sys
import tomllib
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_DIST_CONFIG = REPO_ROOT / "dist-workspace.toml"

SEMVER_RE = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)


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


def parse_semver(tag: str) -> SemVer | None:
    """Parse a release tag with an optional single leading `v` or `V`."""
    if not isinstance(tag, str) or not tag:
        return None
    cleaned = tag[1:] if tag[0] in ("v", "V") else tag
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


def expected_asset_names(dist_config: Path = DEFAULT_DIST_CONFIG) -> tuple[str, ...]:
    """Derive required updater archive and checksum filenames from dist-workspace.toml."""
    with dist_config.open("rb") as stream:
        config = tomllib.load(stream)
    targets = config.get("dist", {}).get("targets")
    if not isinstance(targets, list) or not targets or not all(
        isinstance(target, str) and target for target in targets
    ):
        raise ValueError(f"Expected non-empty [dist].targets list in {dist_config}")

    names: set[str] = set()
    for target in targets:
        ext = "zip" if "windows" in target else "tar.xz"
        archives = [f"ropy-{target}.{ext}"]
        if target.endswith("-apple-darwin"):
            archives.append(f"ropy-{target}-app.tar.xz")
        for archive in archives:
            names.add(archive)
            names.add(f"{archive}.sha256")
    return tuple(sorted(names))


def _validated_assets(
    release: dict[str, Any], expected_assets: Sequence[str]
) -> list[dict[str, Any]] | None:
    raw_assets = release.get("assets")
    if not isinstance(raw_assets, list):
        return None
    expected_set = set(expected_assets)
    by_name: dict[str, dict[str, Any]] = {}
    for asset in raw_assets:
        if not isinstance(asset, dict):
            continue
        name = asset.get("name")
        if not isinstance(name, str) or name not in expected_set:
            continue
        if name in by_name:
            return None
        url = asset.get("browser_download_url")
        size = asset.get("size")
        if (
            not isinstance(url, str)
            or not url.startswith("https://")
            or isinstance(size, bool)
            or not isinstance(size, int)
            or size <= 0
        ):
            return None
        by_name[name] = {
            "name": name,
            "browser_download_url": url,
            "size": size,
        }

    if len(by_name) != len(expected_set):
        return None
    return [by_name[name] for name in sorted(expected_set)]


def build_manifest(
    release: dict[str, Any],
    expected_assets: Sequence[str],
    *,
    is_prerelease: bool,
) -> dict[str, Any] | None:
    """Build a static update manifest from one GitHub Release, or None if incomplete."""
    if not isinstance(release, dict) or release.get("draft"):
        return None
    tag_name = release.get("tag_name")
    if not isinstance(tag_name, str) or not tag_name:
        return None
    assets = _validated_assets(release, expected_assets)
    if assets is None:
        return None
    body = release.get("body")
    return {
        "tag_name": tag_name,
        "body": body if isinstance(body, str) else "",
        "draft": False,
        "prerelease": is_prerelease,
        "assets": assets,
    }


def select_channel_manifests(
    releases: Sequence[dict[str, Any]],
    expected_assets: Sequence[str],
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Select the highest complete SemVer release for stable and prerelease channels.

    `latest.json` tracks the highest complete stable release.
    `prerelease.json` tracks the highest complete non-draft release across both
    stable and prerelease releases so prerelease users upgrade when a newer
    stable release ships.
    """
    if not isinstance(releases, list):
        raise ValueError("Releases payload must be a JSON array")

    best_stable: tuple[SemVer, dict[str, Any]] | None = None
    best_prerelease: tuple[SemVer, dict[str, Any]] | None = None

    for release in releases:
        if not isinstance(release, dict) or release.get("draft"):
            continue
        version = parse_semver(release.get("tag_name", ""))
        if version is None:
            continue
        is_prerelease = bool(release.get("prerelease")) or bool(version.prerelease)
        manifest = build_manifest(
            release, expected_assets, is_prerelease=is_prerelease
        )
        if manifest is None:
            continue

        if (
            best_prerelease is None
            or version.precedence_key() > best_prerelease[0].precedence_key()
        ):
            best_prerelease = (version, manifest)

        if not is_prerelease and (
            best_stable is None
            or version.precedence_key() > best_stable[0].precedence_key()
        ):
            best_stable = (version, manifest)

    if best_stable is None or best_prerelease is None:
        raise ValueError(
            "No complete stable GitHub Release with all expected update assets was found"
        )
    return best_stable[1], best_prerelease[1]


def write_site(
    output_dir: Path,
    stable_manifest: dict[str, Any],
    prerelease_manifest: dict[str, Any],
) -> None:
    """Write static channel manifests under `<output_dir>/updates/`."""
    updates_dir = output_dir / "updates"
    updates_dir.mkdir(parents=True, exist_ok=True)
    for filename, payload in (
        ("latest.json", stable_manifest),
        ("prerelease.json", prerelease_manifest),
    ):
        (updates_dir / filename).write_text(
            json.dumps(payload, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--releases-json",
        required=True,
        help="Path to a JSON array of GitHub Release objects, or '-' to read stdin",
    )
    parser.add_argument(
        "--output-dir",
        required=True,
        type=Path,
        help="Output site root directory where updates/{latest,prerelease}.json are written",
    )
    parser.add_argument(
        "--dist-config",
        type=Path,
        default=DEFAULT_DIST_CONFIG,
        help="Path to dist-workspace.toml defining the required release targets",
    )
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    if args.releases_json == "-":
        raw = sys.stdin.read()
    else:
        raw = Path(args.releases_json).read_text(encoding="utf-8")
    releases = json.loads(raw)
    assets = expected_asset_names(args.dist_config)
    stable_manifest, prerelease_manifest = select_channel_manifests(releases, assets)
    write_site(args.output_dir, stable_manifest, prerelease_manifest)
    print(
        "Generated update manifests: "
        f"latest={stable_manifest['tag_name']}, "
        f"prerelease={prerelease_manifest['tag_name']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
