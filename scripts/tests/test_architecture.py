"""Keep core modules independent of desktop adapters across the workspace."""

from pathlib import Path
import re
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]


class ArchitectureTests(unittest.TestCase):
    def test_gui_does_not_reach_into_application_bootstrap(self):
        # Window resources belong to the GUI/platform boundary. The application
        # composes that boundary; lower layers must not borrow its static state.
        for path in (ROOT / "src/gui").rglob("*.rs"):
            with self.subTest(path=str(path.relative_to(ROOT))):
                self.assertNotRegex(path.read_text(), r"\bcrate::app\b")

    def assert_dependencies_exclude(self, paths, forbidden):
        for path in paths:
            source = path.read_text()
            imports = "\n".join(re.findall(r"\buse\s+([^;]+);", source))
            for dependency in forbidden:
                with self.subTest(path=str(path.relative_to(ROOT)), dependency=dependency):
                    self.assertNotRegex(imports, rf"\b{dependency}\b")
                    self.assertNotRegex(source, rf"\b{dependency}\s*::")

    def test_repository_dependencies_exclude_config(self):
        # Cross-crate presentation/clipboard boundaries for ropy-core are enforced
        # transitively by scripts/check/check_core_dependencies.py.
        paths = [
            ROOT / "crates/ropy-core/src/repository.rs",
            *sorted((ROOT / "crates/ropy-core/src/repository").rglob("*.rs")),
        ]
        self.assert_dependencies_exclude(paths, ("config",))

    def test_desktop_config_dependencies_exclude_presentation(self):
        paths = [
            ROOT / "src/config.rs",
            *sorted((ROOT / "src/config").rglob("*.rs")),
        ]
        self.assert_dependencies_exclude(paths, ("gpui_kit", "gui", "i18n", "rust_embed", "app"))

    def test_clipboard_dependencies_exclude_gpui_runtime(self):
        paths = [ROOT / "src/clipboard.rs", *sorted((ROOT / "src/clipboard").rglob("*.rs"))]
        self.assert_dependencies_exclude(paths, ("gpui_kit", "gui", "app"))

    def test_core_inherits_workspace_lints_but_not_the_app_release(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        self.assertEqual(manifest["workspace"]["default-members"], ["."])
        self.assertIn("crates/ropy-core", manifest["workspace"]["members"])
        core = tomllib.loads((ROOT / "crates/ropy-core/Cargo.toml").read_text())
        self.assertTrue(core["lints"]["workspace"])
        self.assertFalse(core["package"]["publish"])
        self.assertFalse(core["package"]["metadata"]["release"]["release"])
        release_targets = tomllib.loads((ROOT / "release-targets.toml").read_text())
        self.assertEqual(release_targets["package"]["name"], "ropy")

    def test_clipboard_benchmark_uses_the_same_published_clipkit_as_ropy(self):
        versions = set()
        for path in (ROOT / "Cargo.lock", ROOT / "scripts/bench/clipboard/Cargo.lock"):
            with self.subTest(lockfile=path):
                packages = tomllib.loads(path.read_text())["package"]
                releases = [p for p in packages if p["name"] == "clipkit"]
                self.assertEqual(len(releases), 1)
                self.assertEqual(releases[0].get("source"), "registry+https://github.com/rust-lang/crates.io-index")
                versions.add(releases[0]["version"])
        self.assertEqual(len(versions), 1)
