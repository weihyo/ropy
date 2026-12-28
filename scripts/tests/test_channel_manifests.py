"""Behavioral tests for static update channel manifest generation."""

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/generate_channel_manifests.py"


def make_release(
    tag: str,
    asset_names: list[str] | tuple[str, ...],
    *,
    draft: bool = False,
    prerelease: bool = False,
    body: str | None = None,
    extra_assets: list[dict] | None = None,
) -> dict:
    assets = [
        {
            "name": name,
            "browser_download_url": (
                f"https://github.com/weihyo/ropy/releases/download/{tag}/{name}"
            ),
            "size": 64 if name.endswith(".sha256") else 4096,
        }
        for name in asset_names
    ]
    if extra_assets:
        assets.extend(extra_assets)
    return {
        "tag_name": tag,
        "draft": draft,
        "prerelease": prerelease,
        "body": f"Notes for {tag}" if body is None else body,
        "assets": assets,
    }


class ChannelManifestTests(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("channel_manifests", SCRIPT)
        self.module = importlib.util.module_from_spec(spec)
        sys.modules["channel_manifests"] = self.module
        spec.loader.exec_module(self.module)
        self.expected = self.module.expected_asset_names()

    def test_expected_asset_names_matches_release_targets_and_macos_bundles(self):
        self.assertEqual(
            self.expected,
            (
                "ropy-aarch64-apple-darwin-app.tar.xz",
                "ropy-aarch64-apple-darwin-app.tar.xz.sha256",
                "ropy-aarch64-apple-darwin.tar.xz",
                "ropy-aarch64-apple-darwin.tar.xz.sha256",
                "ropy-aarch64-unknown-linux-gnu.tar.xz",
                "ropy-aarch64-unknown-linux-gnu.tar.xz.sha256",
                "ropy-x86_64-pc-windows-msvc.zip",
                "ropy-x86_64-pc-windows-msvc.zip.sha256",
                "ropy-x86_64-unknown-linux-gnu.tar.xz",
                "ropy-x86_64-unknown-linux-gnu.tar.xz.sha256",
            ),
        )

        with tempfile.TemporaryDirectory() as directory:
            empty_config = Path(directory) / "release-targets.toml"
            empty_config.write_text(
                '[package]\nname = "ropy"\ndocs = ["LICENSE"]\n'
                '[dependencies.apt]\npackages = ["pkg-config"]\n'
                '[desktop_test]\ndefault_targets = []\noptional_macos_target = ""\n'
                'targets = []\n',
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                self.module.expected_asset_names(empty_config)

    def test_parse_semver_enforces_semver_rules_and_single_v_prefix(self):
        for invalid in ("", "nightly", "1.2", "vv1.0.0", "01.0.0", "1.0.0-alpha.01", "1.0.0-"):
            with self.subTest(invalid=invalid):
                self.assertIsNone(self.module.parse_semver(invalid))

        ordered = [
            "0.7.5",
            "v0.8.0-1",
            "0.8.0-alpha",
            "0.8.0-alpha.1",
            "0.8.0-alpha.2",
            "V0.8.0-alpha.10",
            "0.8.0-beta",
            "0.8.0-rc.1",
            "0.8.0",
        ]
        parsed = [self.module.parse_semver(tag) for tag in ordered]
        self.assertTrue(all(version is not None for version in parsed))
        keys = [version.precedence_key() for version in parsed]
        self.assertEqual(keys, sorted(keys))
        self.assertEqual(len(set(keys)), len(keys))

    def test_select_channel_manifests_picks_highest_semver_and_filters_extra_assets(self):
        releases = [
            make_release("nightly", self.expected),
            make_release("9.0.0", self.expected, draft=True),
            make_release("0.8.0-alpha.2", self.expected, prerelease=True),
            make_release(
                "0.8.0-alpha.10",
                self.expected,
                prerelease=True,
                extra_assets=[
                    {
                        "name": "ropy-aarch64-apple-darwin.dmg",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.8.0-alpha.10/ropy-aarch64-apple-darwin.dmg",
                        "size": 9999,
                    },
                    {
                        "name": "latest.json",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.8.0-alpha.10/latest.json",
                        "size": 512,
                    },
                ],
            ),
            make_release("0.7.4", self.expected),
            make_release(
                "0.7.5",
                self.expected,
                body="Stable 0.7.5\n第二行",
                # Historical dual-arch macOS releases include extra Intel assets
                # that must be ignored without disqualifying the release.
                extra_assets=[
                    {
                        "name": "ropy-x86_64-apple-darwin-app.tar.xz",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.7.5/ropy-x86_64-apple-darwin-app.tar.xz",
                        "size": 4096,
                    },
                    {
                        "name": "ropy-x86_64-apple-darwin-app.tar.xz.sha256",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.7.5/ropy-x86_64-apple-darwin-app.tar.xz.sha256",
                        "size": 64,
                    },
                    {
                        "name": "ropy-x86_64-apple-darwin.tar.xz",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.7.5/ropy-x86_64-apple-darwin.tar.xz",
                        "size": 4096,
                    },
                    {
                        "name": "ropy-x86_64-apple-darwin.tar.xz.sha256",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.7.5/ropy-x86_64-apple-darwin.tar.xz.sha256",
                        "size": 64,
                    },
                    {
                        "name": "ropy-x86_64-apple-darwin.dmg",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.7.5/ropy-x86_64-apple-darwin.dmg",
                        "size": 9999,
                    },
                ],
            ),
        ]

        stable, prerelease = self.module.select_channel_manifests(releases, self.expected)

        self.assertEqual(stable["tag_name"], "0.7.5")
        self.assertFalse(stable["draft"])
        self.assertFalse(stable["prerelease"])
        self.assertEqual(stable["body"], "Stable 0.7.5\n第二行")
        self.assertEqual([asset["name"] for asset in stable["assets"]], list(self.expected))

        self.assertEqual(prerelease["tag_name"], "0.8.0-alpha.10")
        self.assertFalse(prerelease["draft"])
        self.assertTrue(prerelease["prerelease"])
        self.assertEqual([asset["name"] for asset in prerelease["assets"]], list(self.expected))

    def test_select_channel_manifests_promotes_newer_stable_to_prerelease_channel(self):
        releases = [
            make_release("0.7.5", self.expected),
            make_release("v0.8.0-rc.1", self.expected, prerelease=True),
            make_release("v0.8.0", self.expected),
        ]

        stable, prerelease = self.module.select_channel_manifests(releases, self.expected)

        self.assertEqual(stable["tag_name"], "v0.8.0")
        self.assertFalse(stable["prerelease"])
        self.assertEqual(prerelease["tag_name"], "v0.8.0")
        self.assertIn("/download/v0.8.0/", prerelease["assets"][0]["browser_download_url"])
        self.assertFalse(prerelease["prerelease"])

    def test_select_channel_manifests_respects_github_prerelease_flag_on_clean_semver(self):
        releases = [
            make_release("0.9.0", self.expected, prerelease=True),
            make_release("0.7.5", self.expected, prerelease=False),
        ]

        stable, prerelease = self.module.select_channel_manifests(releases, self.expected)

        self.assertEqual(stable["tag_name"], "0.7.5")
        self.assertFalse(stable["prerelease"])
        self.assertEqual(prerelease["tag_name"], "0.9.0")
        self.assertTrue(prerelease["prerelease"])

    def test_select_channel_manifests_skips_incomplete_and_invalid_releases(self):
        missing_checksum = make_release("0.9.0-alpha.1", self.expected[:-1], prerelease=True)
        http_asset = make_release("0.8.0", self.expected)
        http_asset["assets"][0]["browser_download_url"] = "http://example.com/insecure"
        zero_size = make_release("0.8.1", self.expected)
        zero_size["assets"][0]["size"] = 0
        duplicate_asset = make_release(
            "0.8.2",
            self.expected,
            extra_assets=[dict(make_release("0.8.2", self.expected)["assets"][0])],
        )
        valid_stable = make_release("0.7.5", self.expected)

        stable, prerelease = self.module.select_channel_manifests(
            [missing_checksum, http_asset, zero_size, duplicate_asset, valid_stable],
            self.expected,
        )

        self.assertEqual(stable["tag_name"], "0.7.5")
        self.assertEqual(prerelease["tag_name"], "0.7.5")

    def test_cli_writes_channel_manifests_and_fails_closed_without_stable(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            releases_file = work / "releases.json"
            site_dir = work / "site"
            stable_release = make_release("0.7.5", self.expected)
            stable_release["body"] = None
            releases_file.write_text(
                json.dumps(
                    [
                        make_release("0.8.0-alpha", self.expected, prerelease=True),
                        stable_release,
                    ]
                ),
                encoding="utf-8",
            )

            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--releases-json",
                    str(releases_file),
                    "--output-dir",
                    str(site_dir),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("latest=0.7.5, prerelease=0.8.0-alpha", result.stdout)

            latest = json.loads((site_dir / "updates/latest.json").read_text(encoding="utf-8"))
            prerelease = json.loads(
                (site_dir / "updates/prerelease.json").read_text(encoding="utf-8")
            )
            self.assertEqual(latest["tag_name"], "0.7.5")
            self.assertEqual(latest["body"], "")
            self.assertEqual(prerelease["tag_name"], "0.8.0-alpha")

            failed_site = work / "failed-site"
            only_prerelease = work / "only-prerelease.json"
            only_prerelease.write_text(
                json.dumps([make_release("0.8.0-alpha", self.expected, prerelease=True)]),
                encoding="utf-8",
            )
            failed = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--releases-json",
                    str(only_prerelease),
                    "--output-dir",
                    str(failed_site),
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(failed.returncode, 0)
            self.assertFalse(failed_site.exists())


if __name__ == "__main__":
    unittest.main()
