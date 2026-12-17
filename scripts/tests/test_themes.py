"""Regression tests for the theme checker's runtime parsing contract."""

from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
CHECKER = ROOT / "scripts" / "check" / "check_themes.py"
VALID_THEME = (ROOT / "assets" / "themes" / "ropy-light.toml").read_text(encoding="utf-8")


class ThemeTests(unittest.TestCase):
    def check_theme(self, source, template=VALID_THEME):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            themes = root / "assets" / "themes"
            themes.mkdir(parents=True)
            (themes / "ropy-light.toml").write_text(template, encoding="utf-8")
            (themes / "custom.toml").write_text(source, encoding="utf-8")
            return subprocess.run(
                [sys.executable, str(CHECKER), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )

    def replace_field(self, field: str, value: str, source: str = VALID_THEME) -> str:
        updated, count = re.subn(
            rf"^{re.escape(field)} = .*$",
            lambda _: f"{field} = {value}",
            source,
            flags=re.MULTILINE,
        )
        self.assertEqual(count, 1, f"expected one {field!r} entry in theme template")
        return updated

    def test_theme_runtime_color_formats(self):
        for value in ('"#abc"', '"#11223344"', '"#12gh56"', '42', '""'):
            with self.subTest(value=value):
                result = self.check_theme(self.replace_field("background", value))
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("background", result.stdout)

    def test_theme_valid_toml_and_runtime_rgb_variants_pass(self):
        for value in ("'#aBcDeF' # comment", '"  ABCdef  "', '"#123456"'):
            with self.subTest(value=value):
                result = self.check_theme(self.replace_field("background", value))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_theme_invalid_mode_fails(self):
        for value in ('"sepia"', '"Light"', 'true', '["light"]'):
            with self.subTest(value=value):
                result = self.check_theme(self.replace_field("mode", value))
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("mode", result.stdout)

    def test_theme_invalid_toml_reports_file_without_traceback(self):
        for source in (VALID_THEME + 'background = "#123456"\n', VALID_THEME + 'broken = "unterminated\n'):
            with self.subTest(source=source):
                result = self.check_theme(source)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("custom.toml", result.stdout)
                self.assertIn("TOML", result.stdout)
                self.assertNotIn("Traceback", result.stderr)

    def test_theme_schema_requires_fields_even_when_template_omits_them(self):
        lines = VALID_THEME.splitlines()
        for field in ("background", "mode", "theme_name"):
            filtered = [line for line in lines if not line.startswith(field + " =")]
            self.assertEqual(len(filtered), len(lines) - 1, f"expected one {field!r} line in template")
            source = "\n".join(filtered)
            with self.subTest(field=field):
                result = self.check_theme(source, template=source)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn(field, result.stdout)

    def test_theme_metadata_requires_string_name(self):
        source = self.replace_field("theme_name", "42")
        result = self.check_theme(source)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("theme_name", result.stdout)

    def test_theme_blank_name_fails_like_runtime(self):
        for name in ('""', '"  "', '"\\t"'):
            with self.subTest(name=name):
                source = self.replace_field("theme_name", name)
                result = self.check_theme(source)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("theme_name", result.stdout)

    def test_theme_extra_keys_remain_rejected(self):
        result = self.check_theme(VALID_THEME + 'unexpected = "#123456"\n')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("unexpected", result.stdout)


if __name__ == "__main__":
    unittest.main()
