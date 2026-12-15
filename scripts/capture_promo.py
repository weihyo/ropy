"""Render the README hero with GPUI Kit Driver on macOS."""

import argparse
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def render(binary, output, language):
    """Keep the previous hero until both captures and composition succeed."""
    # Ropy creates each profile beside its PNG. The temporary directory also
    # removes those profiles if a child times out.
    with tempfile.TemporaryDirectory(dir=output.parent) as runtime:
        work = Path(runtime)
        light = work / "list.png"
        grid = work / "grid.png"
        hero = work / output.name
        commands = [
            [binary, "--promo", "--screenshot", "ropy-light", language, light],
            [binary, "--promo", "--screenshot", "--grid", "ropy-dark", language, grid],
            [binary, "--compose-promo", "--hero", hero, light, grid],
        ]
        with tempfile.NamedTemporaryFile(
            mode="w", dir=output.parent, prefix="capture-", suffix=".log", delete=False,
        ) as log:
            try:
                for command in commands:
                    print(*command, file=log, flush=True)
                    subprocess.run(
                        command, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                        check=True, timeout=30,
                    )
                hero.replace(output)
            except (OSError, subprocess.SubprocessError) as error:
                print(error, file=log)
                raise RuntimeError(f"Could not render {output.name}; see {log.name}") from error
        Path(log.name).unlink()


def build_binary():
    """Use Cargo's actual executable path, including configured target overrides."""
    build = subprocess.run(
        ["cargo", "build", "--locked", "-p", "ropy", "--bin", "ropy",
         "--features", "driver", "--message-format=json"],
        cwd=ROOT, stdout=subprocess.PIPE, text=True,
    )
    binary = None
    for line in build.stdout.splitlines():
        message = json.loads(line)
        if message["reason"] == "compiler-message":
            print(message["message"].get("rendered", ""), file=sys.stderr, end="")
        if (message["reason"] == "compiler-artifact" and message["target"]["name"] == "ropy"
                and "bin" in message["target"]["kind"] and message.get("executable")):
            binary = Path(message["executable"])
    build.check_returncode()
    if binary is None:
        raise RuntimeError("Cargo did not report the capture executable")
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "target" / "promo",
                        help="Directory where a successful run replaces ropy-hero.png")
    parser.add_argument("--language", default="en", choices=("en", "zh-CN", "ja"))
    parser.add_argument("--binary", type=Path, help="Reuse a debug Ropy build with --features driver")
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("promotional capture currently requires macOS with Metal")
    if "GPUI_KIT_DRIVER" in os.environ:
        parser.error("unset GPUI_KIT_DRIVER; offscreen capture uses an in-process session")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    binary = (args.binary or build_binary()).resolve(strict=True)
    hero = output / "ropy-hero.png"
    render(binary, hero, args.language)
    print(hero)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
