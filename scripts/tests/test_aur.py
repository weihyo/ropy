"""Behavioral tests for verified AUR PKGBUILD generation."""
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "generate_aur_pkgbuild.py"


class AurTests(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("aur", SCRIPT)
        self.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.module)

    def test_local_render_hashes_archive_icon_and_desktop(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            archive = tmp / "ropy-x86_64-unknown-linux-gnu.tar.xz"
            icon = tmp / "logo.svg"
            desktop = tmp / "ropy.desktop"
            archive_bytes = b"archive-bytes"
            icon_bytes = b"icon-bytes"
            desktop_bytes = b"desktop-bytes"
            archive.write_bytes(archive_bytes)
            icon.write_bytes(icon_bytes)
            desktop.write_bytes(desktop_bytes)

            archive_sha = hashlib.sha256(archive_bytes).hexdigest()
            icon_sha = hashlib.sha256(icon_bytes).hexdigest()
            desktop_sha = hashlib.sha256(desktop_bytes).hexdigest()

            pkgbuild = self.module.render_local(
                "0.7.1", archive, icon_path=icon, desktop_path=desktop
            )
            self.assertIn("pkgver=0.7.1\n", pkgbuild)
            self.assertIn("pkgrel=1\n", pkgbuild)
            self.assertIn(
                f"sha256sums=('{icon_sha}'\n            '{desktop_sha}')\n",
                pkgbuild,
            )
            self.assertIn(f"sha256sums_x86_64=('{archive_sha}')\n", pkgbuild)
            self.assertIn("assets/logo.svg", pkgbuild)
            self.assertIn("/usr/share/icons/hicolor/scalable/apps/ropy.svg", pkgbuild)
            self.assertNotIn("SKIP", pkgbuild)

    def test_prerelease_and_injected_versions_fail(self):
        for version in ("0.7.1-beta.1", "latest", "0.7.1'", "v0.7.1"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                self.module.render_local(version, Path("unused"))

    def test_release_prerelease_draft_and_invalid_digest_fail(self):
        for release in (
            {"isDraft": False, "isPrerelease": True},
            {"isDraft": True, "isPrerelease": False},
            {
                "tagName": "0.7.1",
                "isDraft": False,
                "isPrerelease": False,
                "assets": [{"name": "ropy-x86_64-unknown-linux-gnu.tar.xz", "digest": None}],
            },
            {
                "tagName": "0.7.1",
                "isDraft": False,
                "isPrerelease": False,
                "assets": [{"name": "ropy-x86_64-unknown-linux-gnu.tar.xz", "digest": "sha256:not-hex"}],
            },
        ):
            with self.subTest(release=release), self.assertRaises(ValueError):
                self.module.render_release(release)

    def test_release_uses_published_digest_and_resolves_pkgrel(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            icon = tmp / "logo.svg"
            desktop = tmp / "ropy.desktop"
            icon_bytes = b"icon-v1"
            desktop_bytes = b"desktop-v1"
            icon.write_bytes(icon_bytes)
            desktop.write_bytes(desktop_bytes)
            icon_sha = hashlib.sha256(icon_bytes).hexdigest()
            desktop_sha = hashlib.sha256(desktop_bytes).hexdigest()
            archive_sha = "a" * 64

            release = {
                "tagName": "0.7.1",
                "isDraft": False,
                "isPrerelease": False,
                "assets": [
                    {
                        "name": "ropy-x86_64-unknown-linux-gnu.tar.xz",
                        "digest": "sha256:" + archive_sha,
                    }
                ],
            }

            first = self.module.render_release(
                release, icon_path=icon, desktop_path=desktop
            )
            self.assertIn("pkgrel=1\n", first)
            self.assertIn(
                f"sha256sums=('{icon_sha}'\n            '{desktop_sha}')\n",
                first,
            )
            self.assertIn(f"sha256sums_x86_64=('{archive_sha}')\n", first)

            # Re-running with identical inputs keeps pkgrel=1 so git diff stays empty.
            unchanged = self.module.render_release(
                release, icon_path=icon, desktop_path=desktop, existing_pkgbuild=first
            )
            self.assertEqual(unchanged, first)

            # Packaging-only change on the same version bumps pkgrel.
            desktop.write_bytes(b"desktop-v2")
            bumped = self.module.render_release(
                release, icon_path=icon, desktop_path=desktop, existing_pkgbuild=first
            )
            self.assertIn("pkgrel=2\n", bumped)

            # New upstream version resets pkgrel to 1.
            next_release = {**release, "tagName": "0.7.2"}
            reset = self.module.render_release(
                next_release, icon_path=icon, desktop_path=desktop, existing_pkgbuild=bumped
            )
            self.assertIn("pkgver=0.7.2\n", reset)
            self.assertIn("pkgrel=1\n", reset)

    def test_cli_rejects_mixed_release_json_and_positional_arguments(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            release_json = tmp / "release.json"
            release_json.write_text(
                json.dumps(
                    {
                        "tagName": "0.7.1",
                        "isDraft": False,
                        "isPrerelease": False,
                        "assets": [
                            {
                                "name": "ropy-x86_64-unknown-linux-gnu.tar.xz",
                                "digest": "sha256:" + "a" * 64,
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            archive = tmp / "ropy-x86_64-unknown-linux-gnu.tar.xz"
            archive.write_bytes(b"archive")
            output = tmp / "PKGBUILD"

            for extra in (("0.7.1",), ("0.7.1", str(archive))):
                with self.subTest(extra=extra):
                    result = subprocess.run(
                        [
                            sys.executable,
                            str(SCRIPT),
                            "--release-json",
                            str(release_json),
                            *extra,
                            str(output),
                        ],
                        capture_output=True,
                        text=True,
                        check=False,
                    )
                    self.assertEqual(result.returncode, 2, result.stderr)
                    self.assertIn("Do not pass positional", result.stderr)
                    self.assertFalse(output.exists())
