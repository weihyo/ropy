"""Regression tests for translation references in the lightweight gate."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


CHECKER = Path(__file__).resolve().parents[1] / "check" / "check_i18n.py"


class I18nTests(unittest.TestCase):
    def check_source(self, source, english='known = "Known"\n', chinese=None):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            locales = root / "assets" / "locales"
            locales.mkdir(parents=True)
            (root / "src").mkdir()
            for name in ("en", "zh-CN"):
                (locales / f"{name}.toml").write_text(english if name == "en" or chinese is None else chinese, encoding="utf-8")
            (root / "src" / "main.rs").write_text(source, encoding="utf-8")
            return subprocess.run(
                [sys.executable, str(CHECKER), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )

    def test_i18n_unknown_translation_reference_fails(self):
        for reference in (
            't!("missing_key")',
            'rust_i18n::t!("missing_key", count = 3)',
            't!(\n"missing_key", locale = "ja")',
            'label_key: "missing_key"',
        ):
            with self.subTest(reference=reference):
                result = self.check_source('t!("known"); ' + reference)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("missing_key", result.stdout)

    def test_i18n_unrelated_map_lookup_does_not_require_translation(self):
        result = self.check_source('t!("known"); map.get("not_a_translation");')
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_i18n_unrelated_map_lookup_does_not_hide_unused_translation(self):
        result = self.check_source('map.get("known");')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("UNUSED", result.stdout)

    def test_i18n_locale_placeholder_mismatch_fails(self):
        result = self.check_source('t!("known", count = 3)',
                                   'known = "%{count} files"\n',
                                   'known = "%{total} 个文件"\n')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("placeholder", result.stdout.lower())

    def test_i18n_matching_placeholders_pass(self):
        result = self.check_source('t!("known", count = 3)',
                                   'known = "%{count} files"\n',
                                   'known = "%{count} 个文件"\n')
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_i18n_ignores_non_translation_key_fields_while_checking_label_key(self):
        passing = self.check_source(
            't!("known"); let s = Entry { activation_key: "ignored_a", preview_key: "ignored_b" };'
        )
        self.assertEqual(passing.returncode, 0, passing.stdout + passing.stderr)

        unused = self.check_source(
            'let s = Entry { activation_key: "known", preview_key: "known" };'
        )
        self.assertNotEqual(unused.returncode, 0, unused.stdout)
        self.assertIn("UNUSED", unused.stdout)

        label_key_pass = self.check_source('let s = Entry { label_key: "known" };')
        self.assertEqual(label_key_pass.returncode, 0, label_key_pass.stdout + label_key_pass.stderr)

    def test_i18n_invalid_toml_fails(self):
        result = self.check_source('t!("known")', 'known = "unterminated\n')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("ERROR:", result.stdout)
        self.assertNotIn("Traceback", result.stderr)

    def test_i18n_invalid_utf8_toml_fails_without_traceback(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            locales = root / "assets" / "locales"
            locales.mkdir(parents=True)
            (root / "src").mkdir()
            (locales / "en.toml").write_bytes(b'known = "\xff\xfe"\n')
            (locales / "zh-CN.toml").write_text('known = "Known"\n', encoding="utf-8")
            (root / "src" / "main.rs").write_text('t!("known");', encoding="utf-8")
            result = subprocess.run(
                [sys.executable, str(CHECKER), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("ERROR:", result.stdout)
            self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
