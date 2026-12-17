#!/usr/bin/env python3
"""
i18n locale file checker.

Checks:
  1. Whether every key in en.toml is actually referenced in the Rust source.
  2. Whether every non-template locale file has exactly the same keys as en.toml
     (no missing keys, no extra keys).
  3. Whether source translation references exist in en.toml.
  4. Valid TOML string catalogues and matching named placeholders across locales.

Usage:
    python3 scripts/check/check_i18n.py [--root <project-root>]

Exit code is non-zero when any issue is found.
"""

import argparse
import re
import sys
import tomllib
from pathlib import Path


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

TRANSLATION_KEY_FIELDS = ("label_key",)
PLACEHOLDER_PATTERN = re.compile(r"%\{(\w+)\}")


def load_translations(path: Path) -> dict[str, str]:
    """Parse the flat TOML catalogue, rejecting malformed or non-string entries."""
    with path.open("rb") as source:
        translations = tomllib.load(source)
    if any(not isinstance(value, str) for value in translations.values()):
        raise ValueError(f"{path}: translation values must be strings")
    return translations


def collect_used_keys(src_root: Path) -> set[str]:
    """Find literal t! keys and explicitly named dynamic translation key fields."""
    direct_pattern = re.compile(r'\bt!\s*[(\[{]\s*"([^"]+)"')
    # Only explicit translation-key struct fields (e.g. ``label_key: "theme_color_background"``)
    # so unrelated fields such as ``activation_key`` or ``preview_key`` are ignored.
    field_names = "|".join(re.escape(name) for name in TRANSLATION_KEY_FIELDS)
    field_key_pattern = re.compile(rf'\b(?:{field_names})\s*:\s*"([^"]+)"')
    used: set[str] = set()
    for rs_file in sorted(src_root.rglob("*.rs")):
        text = rs_file.read_text(encoding="utf-8")
        for m in direct_pattern.finditer(text):
            used.add(m.group(1))
        for m in field_key_pattern.finditer(text):
            used.add(m.group(1))
    return used


# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------

def check_unused_keys(template_keys: list[str], used_keys: set[str]) -> list[str]:
    """Return keys that exist in the template but are never used in source."""
    return [k for k in template_keys if k not in used_keys]


def check_locale_consistency(
    template_keys: list[str],
    translations: dict[str, str],
) -> tuple[list[str], list[str]]:
    """Return (missing_keys, extra_keys) for a non-template locale file."""
    template_set = set(template_keys)
    locale_keys = list(translations)
    locale_set = set(locale_keys)

    missing = [k for k in template_keys if k not in locale_set]
    extra = [k for k in locale_keys if k not in template_set]
    return missing, extra


def check_all_locales(
    root: Path,
    template_keys: list[str],
    catalogues: dict[Path, dict[str, str]],
    other_locales: list[Path],
) -> list[tuple[Path, list[str], list[str]]]:
    """Return per-locale (relative_path, missing_keys, extra_keys) mismatches."""
    locale_issues: list[tuple[Path, list[str], list[str]]] = []
    for locale_path in other_locales:
        missing, extra = check_locale_consistency(template_keys, catalogues[locale_path])
        if missing or extra:
            locale_issues.append((locale_path.relative_to(root), missing, extra))
    return locale_issues


def check_placeholders(
    template: dict[str, str],
    catalogues: dict[Path, dict[str, str]],
    other_locales: list[Path],
) -> list[str]:
    """Return formatted mismatch descriptions when named placeholders differ across locales."""
    placeholder_issues: list[str] = []
    for path in other_locales:
        for key in sorted(template.keys() & catalogues[path].keys()):
            expected = set(PLACEHOLDER_PATTERN.findall(template[key]))
            actual = set(PLACEHOLDER_PATTERN.findall(catalogues[path][key]))
            if expected != actual:
                placeholder_issues.append(
                    f"{path.name}: {key}: expected {sorted(expected)}, got {sorted(actual)}"
                )
    return placeholder_issues


# ---------------------------------------------------------------------------
# Reporting
# ---------------------------------------------------------------------------

_RED   = "\033[31m"
_YELLOW = "\033[33m"
_GREEN = "\033[32m"
_BOLD  = "\033[1m"
_RESET = "\033[0m"


def _color(text: str, code: str) -> str:
    return f"{code}{text}{_RESET}"


def print_section(title: str) -> None:
    print(f"\n{_BOLD}{title}{_RESET}")
    print("─" * len(title))


def report_issues(
    placeholder_issues: list[str],
    missing_references: list[str],
    unused: list[str],
    locale_issues: list[tuple[Path, list[str], list[str]]],
) -> int:
    """Print detailed diagnostics for all failing categories and return their count."""
    issues = sum(
        bool(group)
        for group in (placeholder_issues, missing_references, unused, locale_issues)
    )
    if placeholder_issues:
        print_section("Placeholder mismatch between locales")
        for issue in placeholder_issues:
            print(f"  {issue}")
    if missing_references:
        print_section("Source translation keys missing from en.toml")
        for key in missing_references:
            print(f"  {_color('MISSING', _RED)}  {key}")
    if unused:
        print_section("Check 1 · Keys in en.toml not referenced in source code")
        for key in unused:
            print(f"  {_color('UNUSED', _YELLOW)}  {key}")
    if locale_issues:
        print_section("Check 2 · Key parity between en.toml and other locales")
        for rel, missing, extra in locale_issues:
            print(f"\n  {_BOLD}{rel}{_RESET}")
            for key in missing:
                print(f"    {_color('MISSING', _RED)}  {key}")
            for key in extra:
                print(f"    {_color('EXTRA  ', _YELLOW)}  {key}")

    print()
    print(_color(f"✗  {issues} issue(s) found.", _RED + _BOLD))
    return issues


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        default=".",
        help="Project root directory (default: current directory)",
    )
    args = parser.parse_args()

    root = Path(args.root).resolve()
    locales_dir = root / "assets" / "locales"
    src_dir = root / "src"
    template_path = locales_dir / "en.toml"

    # Sanity checks
    if not template_path.exists():
        print(_color(f"ERROR: template not found: {template_path}", _RED))
        return 1
    if not src_dir.is_dir():
        print(_color(f"ERROR: source directory not found: {src_dir}", _RED))
        return 1

    locale_paths = sorted(locales_dir.glob("*.toml"))
    try:
        catalogues = {path: load_translations(path) for path in locale_paths}
        used_keys = collect_used_keys(src_dir)
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError, ValueError) as error:
        print(_color(f"ERROR: {error}", _RED))
        return 1

    template = catalogues[template_path]
    template_keys = list(template)
    other_locales = [path for path in locale_paths if path.name != "en.toml"]

    missing_references = sorted(used_keys - set(template_keys))
    unused = check_unused_keys(template_keys, used_keys)
    locale_issues = check_all_locales(root, template_keys, catalogues, other_locales)
    placeholder_issues = check_placeholders(template, catalogues, other_locales)

    if any((placeholder_issues, missing_references, unused, locale_issues)):
        report_issues(placeholder_issues, missing_references, unused, locale_issues)
        return 1

    num_locales = len(other_locales)
    print(_color(f"✓ i18n: {len(template_keys)} keys, {num_locales} locale(s), all OK", _GREEN + _BOLD))
    return 0


if __name__ == "__main__":
    sys.exit(main())
