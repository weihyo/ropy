"""Icon checks distinguish source-relative includes from asset identifiers."""

import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "check/check_icons.py"
SPEC = importlib.util.spec_from_file_location("check_icons", SCRIPT)
icons = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(icons)


class IconTests(unittest.TestCase):
    def test_icons_resolve_includes_relative_to_each_rust_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "assets/icons").mkdir(parents=True)
            (root / "src/nested").mkdir(parents=True)
            for name in ("embedded.svg", "bytes.png", "runtime.svg", "method.svg"):
                (root / "assets/icons" / name).write_text("icon")
            (root / "src/nested/view.rs").write_text('''
include_str!("../../assets/icons/embedded.svg");
include_bytes!("../../assets/icons/bytes.png");
Assets::get("icons/runtime.svg");
Icon::empty().path("icons/method.svg");
include_str!("fixture.svg");
''')
            # Source-local images are valid includes, not bundled asset identifiers.
            (root / "src/nested/fixture.svg").write_text("fixture")
            result = subprocess.run([sys.executable, str(SCRIPT), "--root", str(root)],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            (root / "src/nested/view.rs").write_text('include_bytes!("../../assets/icons/missing.png");')
            missing = icons.check_missing_icons(icons.collect_asset_icons(root / "assets"),
                                                icons.collect_referenced_icons(root / "src"))
            self.assertEqual(missing, ["icons/missing.png"])

    def test_icons_checkout_under_locales_ancestor_still_finds_icons(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "locales" / "ropy"
            (root / "assets/icons").mkdir(parents=True)
            (root / "assets/locales").mkdir(parents=True)
            (root / "src").mkdir(parents=True)
            (root / "assets/icons/used.svg").write_text("used")
            (root / "assets/icons/orphan.svg").write_text("orphan")
            (root / "assets/locales/ignored.svg").write_text("locale-dir")
            (root / "src/main.rs").write_text('Assets::get("icons/used.svg");')

            failing = subprocess.run(
                [sys.executable, str(SCRIPT), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )
            self.assertNotEqual(failing.returncode, 0)
            self.assertIn("icons/orphan.svg", failing.stdout)
            self.assertNotIn("ignored.svg", failing.stdout)

            (root / "assets/icons/orphan.svg").unlink()
            passing = subprocess.run(
                [sys.executable, str(SCRIPT), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(passing.returncode, 0, passing.stdout + passing.stderr)
            self.assertIn("1 in assets, 1 referenced", passing.stdout)

    def test_icons_handle_uppercase_extensions_and_ignore_non_icon_assets(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "assets/icons").mkdir(parents=True)
            (root / "assets/themes").mkdir(parents=True)
            (root / "src").mkdir(parents=True)
            (root / "assets/icons/LOGO.PNG").write_bytes(b"png")
            (root / "assets/themes/dark.toml").write_text('theme_name = "Dark"\n')

            (root / "src/main.rs").write_text(
                'Assets::get("icons/LOGO.PNG");\nAssets::get("themes/dark.toml");\n'
            )
            passing = subprocess.run(
                [sys.executable, str(SCRIPT), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(passing.returncode, 0, passing.stdout + passing.stderr)

            (root / "src/main.rs").write_text('Assets::get("themes/dark.toml");\n')
            unused = subprocess.run(
                [sys.executable, str(SCRIPT), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )
            self.assertNotEqual(unused.returncode, 0)
            self.assertIn("icons/LOGO.PNG", unused.stdout)
            self.assertNotIn("themes/dark.toml", unused.stdout)


if __name__ == "__main__":
    unittest.main()
