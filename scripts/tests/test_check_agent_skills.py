"""Regression tests for the vendored agent skill snapshot checker."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
CHECKER = ROOT / "scripts" / "check" / "check_agent_skills.py"
COMMIT = "9c586e3a6ee147841a75aed97a33dcc8f47a870f"
CARGO_TOML = """[dependencies]
gpui-kit = { version = "1.0.0", default-features = false, features = ["gpui-pre", "component"] }
[dev-dependencies]
gpui-kit = { version = "1.0.0", features = ["gpui-pre", "test-support"] }
"""
CARGO_LOCK = """version = 4

[[package]]
name = "gpui-kit"
version = "1.0.0"

[[package]]
name = "gpui"
version = "0.3.0"
"""
ADAPTER = f"""Ropy pins GPUI Kit 1.0.0 with the gpui 0.3.0 engine at commit `{COMMIT}`.
"""


class AgentSkillTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "Cargo.toml").write_text(CARGO_TOML, encoding="utf-8")
        (self.root / "Cargo.lock").write_text(CARGO_LOCK, encoding="utf-8")
        self.write(".agents/skills/ropy-gpui/SKILL.md", ADAPTER)
        self.write(".agents/skills/gpui-kit/SKILL.md", "# GPUI Kit\n")
        self.write(".agents/skills/gpui-kit/references/usage.md", "Upstream usage.\n")
        self.write(".agents/skills/gpui-kit-design-guides/SKILL.md", "# Design\n")
        manifest = {
            name: {
                "commit": COMMIT,
                "path": f".agents/skills/{name}",
                "sha256": "",
                "tag": "v1.0.0",
            }
            for name in ("gpui-kit", "gpui-kit-design-guides")
        }
        self.write(".agents/official-snapshots.json", json.dumps(manifest))
        self.run_checker("--update")

    def write(self, relative: str, text: str) -> Path:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def run_checker(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(CHECKER), "--root", str(self.root), *args],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_unchanged_snapshots_and_recorded_versions_pass(self):
        result = self.run_checker()
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("versions recorded in the adapter", result.stdout)

    def test_modified_snapshot_file_fails(self):
        self.write(".agents/skills/gpui-kit/SKILL.md", "# GPUI Kit\n\nLocal edit.\n")
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("content differs from the recorded gpui-kit snapshot", result.stdout)

    def test_added_snapshot_file_fails(self):
        self.write(".agents/skills/gpui-kit/references/local-notes.md", "Local notes.\n")
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("content differs", result.stdout)

    def test_recorded_revision_must_appear_in_the_adapter(self):
        self.write(".agents/skills/ropy-gpui/SKILL.md", ADAPTER.replace(COMMIT, "0" * 40))
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not record the gpui-kit commit", result.stdout)

    def test_declared_versions_must_appear_in_the_adapter(self):
        (self.root / "Cargo.toml").write_text(CARGO_TOML.replace("1.0.0", "1.0.1"), encoding="utf-8")
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not record gpui-kit 1.0.1", result.stdout)

    def test_locked_gpui_kit_must_match_the_manifest(self):
        self.write("Cargo.lock", CARGO_LOCK.replace("1.0.0", "1.0.1"))
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("locked gpui-kit", result.stdout)

    def test_locked_gpui_version_must_appear_in_the_adapter(self):
        self.write("Cargo.lock", CARGO_LOCK.replace("0.3.0", "0.4.0"))
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not record gpui 0.4.0", result.stdout)

    def test_missing_gpui_reports_the_required_engine(self):
        self.write("Cargo.lock", CARGO_LOCK.replace('name = "gpui"', 'name = "gpui-pre"'))
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Cargo.lock: missing gpui package", result.stdout)

    def test_dev_dependency_drift_reports_the_mismatched_declaration(self):
        normal, dev = CARGO_TOML.split("[dev-dependencies]")
        self.write("Cargo.toml", normal + "[dev-dependencies]" + dev.replace("1.0.0", "0.13.0"))
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev-dependencies.gpui-kit version '0.13.0'", result.stdout)

    def test_update_accepts_a_replaced_snapshot(self):
        self.write(".agents/skills/gpui-kit/SKILL.md", "# GPUI Kit\n\nReplacement.\n")
        updated = self.run_checker("--update")
        self.assertEqual(updated.returncode, 0, updated.stdout)
        result = self.run_checker()
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_missing_manifest_entry_fails(self):
        manifest = json.loads((self.root / ".agents" / "official-snapshots.json").read_text())
        del manifest["gpui-kit-design-guides"]
        self.write(".agents/official-snapshots.json", json.dumps(manifest))
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not record the gpui-kit-design-guides snapshot", result.stdout)

    def test_missing_snapshot_directory_fails(self):
        target = self.root / ".agents" / "skills" / "gpui-kit-design-guides"
        for path in sorted(target.rglob("*"), reverse=True):
            path.unlink()
        target.rmdir()
        result = self.run_checker()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("snapshot directory is missing", result.stdout)

    def test_version_match_respects_version_boundaries(self):
        for rejected in ("10.3.0", "0.3.0.1", "0.3.0-alpha"):
            with self.subTest(version=rejected):
                self.write(".agents/skills/ropy-gpui/SKILL.md", ADAPTER.replace("0.3.0", rejected))
                result = self.run_checker()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("does not record gpui 0.3.0", result.stdout)

        self.write(
            ".agents/skills/ropy-gpui/SKILL.md",
            f"Ropy pins GPUI Kit 1.0.0 at commit `{COMMIT}` using gpui 0.3.0.\n",
        )
        passing = self.run_checker()
        self.assertEqual(passing.returncode, 0, passing.stdout)

    def test_duplicate_locked_gpui_or_gpui_kit_packages_fail(self):
        for package, extra_version in (("gpui", "0.2.0"), ("gpui-kit", "0.9.0")):
            with self.subTest(package=package):
                self.write(
                    "Cargo.lock",
                    CARGO_LOCK + f'\n[[package]]\nname = "{package}"\nversion = "{extra_version}"\n',
                )
                result = self.run_checker()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"Cargo.lock: multiple {package} packages found", result.stdout)

    def test_update_with_missing_snapshot_directory_leaves_manifest_untouched(self):
        self.write(".agents/skills/gpui-kit/SKILL.md", "# GPUI Kit\n\nModified.\n")
        target = self.root / ".agents" / "skills" / "gpui-kit-design-guides"
        for path in sorted(target.rglob("*"), reverse=True):
            path.unlink()
        target.rmdir()
        manifest_path = self.root / ".agents" / "official-snapshots.json"
        before = manifest_path.read_text(encoding="utf-8")

        result = self.run_checker("--update")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("snapshot directory is missing", result.stdout)
        self.assertEqual(manifest_path.read_text(encoding="utf-8"), before)


if __name__ == "__main__":
    unittest.main()
