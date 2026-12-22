"""Behavioral tests for verified AUR PKGBUILD generation."""
import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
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
        for version in ("0.7.1-beta.1", "latest", "0.7.1'", "V0.7.1", "vv0.7.1", "v0.7.1$(id)"):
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

    def test_prerelease_tracks_rc_then_stable_without_changing_package_identity(self):
        release = {
            "tagName": "0.8.0-rc.1",
            "isPrerelease": True,
            "isDraft": False,
            "assets": [{
                "name": "ropy-x86_64-unknown-linux-gnu.tar.xz",
                "digest": "sha256:" + "a" * 64,
            }],
        }
        render = self.module.render_release
        with self.assertRaises(ValueError):
            render(release)
        with self.assertRaises(ValueError):
            render({**release, "isDraft": True}, prerelease=True)
        rc = render(release, prerelease=True, pkgrel_override=2)
        self.assertIn("pkgver=0.8.0rc.1\n", rc)
        self.assertIn("/download/0.8.0-rc.1/", rc)
        self.assertIn("/tags/0.8.0-rc.1/assets/logo.svg", rc)
        self.assertEqual(render(release, prerelease=True, existing_pkgbuild=rc), rc)
        next_rc = render({**release, "tagName": "v0.8.1-rc.1"}, prerelease=True, existing_pkgbuild=rc)
        self.assertIn("pkgver=0.8.1rc.1\npkgrel=1\n", next_rc)
        self.assertIn("/download/v0.8.1-rc.1/", next_rc)
        self.assertIn("/tags/v0.8.1-rc.1/assets/logo.svg", next_rc)
        final = {**release, "tagName": "v0.8.1", "isPrerelease": False}
        stable = render(final, prerelease=True, existing_pkgbuild=next_rc)
        self.assertIn("pkgver=0.8.1\npkgrel=1\n", stable)
        self.assertIn("/download/v0.8.1/", stable)
        self.assertIn("/tags/v0.8.1/assets/logo.svg", stable)
        self.assertIn("pkgver=0.8.1\n", render(final))
        for recipe in (rc, next_rc, stable):
            self.assertIn("pkgname=ropy-prerelease-bin\n", recipe)
            self.assertIn('provides=("ropy=$pkgver")', recipe)
            self.assertIn("conflicts=('ropy')", recipe)

    def test_legacy_stable_icon_uses_tagged_png_and_pixmaps(self):
        recipe = self.module.render_pkgbuild("0.7.5", *(["a" * 64] * 3), icon_format="png")
        self.assertIn("/assets/logo.png", recipe)
        self.assertIn("/usr/share/pixmaps/ropy.png", recipe)

    def test_unsupported_prerelease_versions_are_not_interpolated_into_recipes(self):
        for tag in ("0.8.0-", "0.8.0-rc.01", "0.8.0-rc.1$(id)", "0.8.0-dev"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                self.module.render_local(tag, Path("unused"), prerelease=True)

    @unittest.skipUnless(shutil.which("vercmp"), "requires Arch pacman")
    def test_pacman_can_upgrade_across_prereleases_and_final_release(self):
        tags = [
            "0.7.5", "0.8.0-alpha", "0.8.0-alpha.1", "0.8.0-beta",
            "0.8.0-rc.1", "0.8.0-rc.2", "0.8.0-rc.10", "0.8.0",
        ]
        versions = [self.module.arch_version(tag, prerelease=True) for tag in tags]
        for old, new in zip(versions, versions[1:]):
            with self.subTest(old=old, new=new):
                order = subprocess.check_output(["vercmp", old + "-2", new + "-1"], text=True)
                self.assertLess(int(order), 0)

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
