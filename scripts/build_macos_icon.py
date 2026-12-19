#!/usr/bin/env python3
"""Generate and compile Ropy's macOS Liquid Glass .icon bundle from assets/logo.svg."""

from __future__ import annotations

import argparse
import copy
import json
import os
import plistlib
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

SVG_NS = "http://www.w3.org/2000/svg"
CANVAS_SIZE = 1024
SPLIT_Y = 522
# Center the logo paper (x=144..870, y=138..866) on the 1024x1024 canvas when
# Icon Composer supplies the native drop shadow instead of the offset SVG shadow.
PAPER_TRANSLATE = (5, 10)
PAPER_SCALE = 0.95
MIN_ACTOOL_VERSION = (26,)
DEFAULT_ICON_NAME = "Ropy"
DEFAULT_MIN_DEPLOYMENT_TARGET = "10.15"

_HEX_COLOR_RE = re.compile(r"^#([0-9a-fA-F]{6})$")


def _svg_tag(local: str) -> str:
    return f"{{{SVG_NS}}}{local}"


def _hex_to_icon_srgb(color: str) -> str:
    match = _HEX_COLOR_RE.match(color.strip())
    if not match:
        raise ValueError(f"Expected #RRGGBB hex stop-color, got: {color!r}")
    raw = match.group(1)
    r = int(raw[0:2], 16) / 255.0
    g = int(raw[2:4], 16) / 255.0
    b = int(raw[4:6], 16) / 255.0
    return f"srgb:{r:.5f},{g:.5f},{b:.5f},1.00000"


def _find_by_id(root: ET.Element, element_id: str) -> ET.Element:
    for elem in root.iter():
        if elem.attrib.get("id") == element_id:
            return elem
    raise ValueError(f"Missing required SVG element id={element_id!r}")


def _gradient_stops(gradient: ET.Element) -> list[str]:
    colors = [
        stop.attrib["stop-color"]
        for stop in gradient.findall(_svg_tag("stop"))
        if "stop-color" in stop.attrib
    ]
    if not colors:
        grad_id = gradient.attrib.get("id", "<unnamed>")
        raise ValueError(f"Gradient {grad_id!r} has no stop-color definitions")
    return colors


def _serialize_svg(root: ET.Element) -> str:
    ET.register_namespace("", SVG_NS)
    return ET.tostring(root, encoding="unicode") + "\n"


def _build_paper_svg(defs: ET.Element, paper_group: ET.Element) -> str:
    svg = ET.Element(
        _svg_tag("svg"),
        {
            "width": str(CANVAS_SIZE),
            "height": str(CANVAS_SIZE),
            "viewBox": f"0 0 {CANVAS_SIZE} {CANVAS_SIZE}",
        },
    )
    svg.append(copy.deepcopy(defs))
    dx, dy = PAPER_TRANSLATE
    wrapper = ET.SubElement(svg, _svg_tag("g"), {"transform": f"translate({dx}, {dy})"})
    wrapper.append(copy.deepcopy(paper_group))
    return _serialize_svg(svg)


def _build_background_svg(teal_top: ET.Element, teal_bot: ET.Element) -> str:
    svg = ET.Element(
        _svg_tag("svg"),
        {
            "width": str(CANVAS_SIZE),
            "height": str(CANVAS_SIZE),
            "viewBox": f"0 0 {CANVAS_SIZE} {CANVAS_SIZE}",
        },
    )
    defs = ET.SubElement(svg, _svg_tag("defs"))

    top_grad = copy.deepcopy(teal_top)
    top_grad.set("x1", "0")
    top_grad.set("y1", "0")
    top_grad.set("x2", "0")
    top_grad.set("y2", str(SPLIT_Y))
    defs.append(top_grad)

    bot_grad = copy.deepcopy(teal_bot)
    bot_grad.set("x1", "0")
    bot_grad.set("y1", str(SPLIT_Y))
    bot_grad.set("x2", "0")
    bot_grad.set("y2", str(CANVAS_SIZE))
    defs.append(bot_grad)

    # Paint the full canvas with the lower gradient first so rasterization at
    # fractional split heights never produces a semi-transparent seam.
    ET.SubElement(
        svg,
        _svg_tag("rect"),
        {
            "x": "0",
            "y": "0",
            "width": str(CANVAS_SIZE),
            "height": str(CANVAS_SIZE),
            "fill": "url(#teal-bot)",
        },
    )
    ET.SubElement(
        svg,
        _svg_tag("rect"),
        {
            "x": "0",
            "y": "0",
            "width": str(CANVAS_SIZE),
            "height": str(SPLIT_Y),
            "fill": "url(#teal-top)",
        },
    )
    return _serialize_svg(svg)


def stage_icon_bundle(source_svg: Path, bundle_dir: Path) -> None:
    """Derive a macOS Icon Composer .icon directory directly from assets/logo.svg."""
    tree = ET.parse(source_svg)
    root = tree.getroot()
    defs = root.find(_svg_tag("defs"))
    if defs is None:
        raise ValueError(f"{source_svg} is missing <defs>")

    paper_group = _find_by_id(root, "logo-paper")
    teal_top = _find_by_id(defs, "teal-top")
    teal_bot = _find_by_id(defs, "teal-bot")

    top_color = _hex_to_icon_srgb(_gradient_stops(teal_top)[0])
    bot_color = _hex_to_icon_srgb(_gradient_stops(teal_bot)[-1])

    assets_dir = bundle_dir / "Assets"
    assets_dir.mkdir(parents=True, exist_ok=True)
    (assets_dir / "paper.svg").write_text(
        _build_paper_svg(defs, paper_group), encoding="utf-8"
    )
    (assets_dir / "background.svg").write_text(
        _build_background_svg(teal_top, teal_bot), encoding="utf-8"
    )

    icon_spec = {
        "fill": {"linear-gradient": [top_color, bot_color]},
        "groups": [
            {
                "layers": [
                    {
                        "glass": False,
                        "image-name": "paper.svg",
                        "name": "paper",
                        "position": {
                            "scale": PAPER_SCALE,
                            "translation-in-points": [0, 0],
                        },
                    }
                ],
                "shadow": {"kind": "neutral", "opacity": 0.45},
            },
            {
                "hidden-specializations": [
                    {"appearance": "dark", "value": True},
                    {"appearance": "tinted", "value": True},
                ],
                "layers": [
                    {
                        "glass": False,
                        "image-name": "background.svg",
                        "name": "background",
                    }
                ],
            },
        ],
        "supported-platforms": {"squares": ["macOS"]},
    }
    (bundle_dir / "icon.json").write_text(
        json.dumps(icon_spec, indent=2) + "\n", encoding="utf-8"
    )


def parse_actool_version(plist_bytes: bytes) -> tuple[int, ...] | None:
    """Extract the numeric short-bundle-version tuple from `actool --version`."""
    try:
        payload = plistlib.loads(plist_bytes)
    except Exception:
        return None
    info = payload.get("com.apple.actool.version")
    if not isinstance(info, dict):
        return None
    raw = info.get("short-bundle-version")
    if not isinstance(raw, str):
        return None
    parts = [int(part) for part in re.findall(r"\d+", raw)]
    return tuple(parts) if parts else None


def _probe_actool_version(env: dict[str, str]) -> tuple[int, ...] | None:
    try:
        result = subprocess.run(
            ["xcrun", "actool", "--version"],
            env=env,
            capture_output=True,
            check=False,
        )
    except FileNotFoundError:
        return None
    if result.returncode != 0:
        return None
    return parse_actool_version(result.stdout)


def resolve_actool_env(
    applications_dir: Path = Path("/Applications"),
    base_env: dict[str, str] | None = None,
) -> dict[str, str]:
    """Return an environment whose `xcrun actool` supports Xcode 26+ .icon bundles."""
    env = dict(os.environ if base_env is None else base_env)
    active_version = _probe_actool_version(env)
    if active_version is not None and active_version >= MIN_ACTOOL_VERSION:
        return env

    best: tuple[tuple[int, ...], dict[str, str]] | None = None
    seen_dev_dirs: set[Path] = set()
    if applications_dir.is_dir():
        for app_path in sorted(applications_dir.glob("Xcode*.app")):
            dev_dir = app_path / "Contents" / "Developer"
            if not dev_dir.is_dir():
                continue
            resolved = dev_dir.resolve()
            if resolved in seen_dev_dirs:
                continue
            seen_dev_dirs.add(resolved)
            candidate_env = dict(env, DEVELOPER_DIR=str(dev_dir))
            version = _probe_actool_version(candidate_env)
            if version is not None and version >= MIN_ACTOOL_VERSION:
                if best is None or version > best[0]:
                    best = (version, candidate_env)

    if best is not None:
        return best[1]

    active_desc = (
        ".".join(str(p) for p in active_version)
        if active_version is not None
        else "unavailable"
    )
    raise RuntimeError(
        "Xcode 26+ actool is required to compile the macOS .icon asset catalog "
        f"(active actool: {active_desc}). Install Xcode 26+ or set DEVELOPER_DIR."
    )


def compile_macos_icon(
    source_svg: Path,
    output_dir: Path,
    *,
    icon_name: str = DEFAULT_ICON_NAME,
    min_deployment_target: str = DEFAULT_MIN_DEPLOYMENT_TARGET,
    applications_dir: Path = Path("/Applications"),
    base_env: dict[str, str] | None = None,
) -> tuple[Path, Path]:
    """Compile source_svg into output_dir/Assets.car and output_dir/<icon_name>.icns."""
    output_dir.mkdir(parents=True, exist_ok=True)
    actool_env = resolve_actool_env(
        applications_dir=applications_dir, base_env=base_env
    )

    with tempfile.TemporaryDirectory(prefix="ropy-icon-") as stage_root:
        stage_path = Path(stage_root)
        icon_bundle = stage_path / f"{icon_name}.icon"
        partial_plist = stage_path / "partial.plist"
        stage_icon_bundle(source_svg, icon_bundle)

        result = subprocess.run(
            [
                "xcrun",
                "actool",
                str(icon_bundle),
                "--compile",
                str(output_dir),
                "--output-format",
                "human-readable-text",
                "--notices",
                "--warnings",
                "--errors",
                "--output-partial-info-plist",
                str(partial_plist),
                "--app-icon",
                icon_name,
                "--include-all-app-icons",
                "--enable-on-demand-resources",
                "NO",
                "--development-region",
                "en",
                "--target-device",
                "mac",
                "--minimum-deployment-target",
                min_deployment_target,
                "--platform",
                "macosx",
            ],
            env=actool_env,
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode != 0:
            detail = (result.stderr or result.stdout).strip()
            raise RuntimeError(f"actool failed with exit {result.returncode}: {detail}")

    assets_car = output_dir / "Assets.car"
    icns_path = output_dir / f"{icon_name}.icns"
    for artifact in (assets_car, icns_path):
        if not artifact.is_file() or artifact.stat().st_size == 0:
            raise RuntimeError(f"actool did not produce non-empty {artifact.name}")
    return assets_car, icns_path


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Compile Ropy's macOS Assets.car and fallback .icns from logo.svg."
    )
    parser.add_argument("--source", type=Path, required=True, help="Path to logo.svg")
    parser.add_argument(
        "--output-dir",
        type=Path,
        required=True,
        help="Directory where Assets.car and <icon-name>.icns are written",
    )
    parser.add_argument(
        "--icon-name",
        default=DEFAULT_ICON_NAME,
        help=f"App icon name (default: {DEFAULT_ICON_NAME})",
    )
    parser.add_argument(
        "--minimum-deployment-target",
        default=DEFAULT_MIN_DEPLOYMENT_TARGET,
        help=f"Minimum macOS deployment target (default: {DEFAULT_MIN_DEPLOYMENT_TARGET})",
    )
    args = parser.parse_args(argv)

    try:
        compile_macos_icon(
            args.source,
            args.output_dir,
            icon_name=args.icon_name,
            min_deployment_target=args.minimum_deployment_target,
        )
    except Exception as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
