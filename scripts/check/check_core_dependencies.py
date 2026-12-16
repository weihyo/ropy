#!/usr/bin/env python3
"""Check Ropy's dependency boundaries on all target platforms."""

from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
PRESENTATION = {
    "global-hotkey", "tray-icon", "enigo", "gtk", "gtk-sys", "gtk4",
    "gtk4-sys", "gdk", "gdk-sys",
}
BENCHMARK_ONLY = {"arboard", "clipboard-rs"}
FORBIDDEN = {
    "ropy-core": PRESENTATION | BENCHMARK_ONLY | {
        "clipkit", "clipboard-win", "wl-clipboard-rs", "x11rb",
    },
    "clipkit": PRESENTATION | BENCHMARK_ONLY | {"ropy", "ropy-core", "redb"},
    "ropy": BENCHMARK_ONLY,
}


def check(package):
    # Cargo only accepts feature flags for workspace members. Inspect clipkit
    # with the features selected by Ropy across all targets.
    features = [] if package == "clipkit" else ["--all-features"]
    result = subprocess.run(
        ["cargo", "tree", "--locked", "-p", package, *features,
         "--target", "all", "--edges", "normal,build,dev", "--prefix", "none",
         "--format", "{p}"],
        cwd=ROOT, capture_output=True, text=True,
    )
    if result.returncode:
        sys.stderr.write(result.stderr)
        return result.returncode
    packages = {line.split()[0] for line in result.stdout.splitlines() if line.strip()}
    forbidden = sorted(name for name in packages
                       if name in FORBIDDEN[package] or (package != "ropy" and name.startswith("gpui")))
    if forbidden:
        print(f"{package} has forbidden dependencies: " + ", ".join(forbidden), file=sys.stderr)
        return 1
    print(f"{package} dependency boundary OK (all target platforms).")
    return 0


def main():
    for package in FORBIDDEN:
        code = check(package)
        if code:
            return code
    return 0


if __name__ == "__main__":
    sys.exit(main())
