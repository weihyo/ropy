"""Exercise release packaging without compiling Ropy or publishing a release."""

import hashlib
import importlib.util
import json
import os
import plistlib
import shutil
import signal
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET


ROOT = Path(__file__).resolve().parents[2]


def load_script_module(name: str, relative_path: str):
    spec = importlib.util.spec_from_file_location(name, ROOT / relative_path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    # Dataclasses resolve postponed annotations through the module registry.
    with patch.dict(sys.modules, {name: module}):
        spec.loader.exec_module(module)
    return module


def actool_version_plist(version: str) -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" '
        '"http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
        '<plist version="1.0"><dict>'
        '<key>com.apple.actool.version</key><dict>'
        f'<key>short-bundle-version</key><string>{version}</string>'
        '</dict></dict></plist>\n'
    )


class ReleaseTests(unittest.TestCase):
    def test_release_targets_preserve_supported_runners_and_archive_layouts(self):
        release_mod = load_script_module("release", "scripts/release.py")
        config = release_mod.load_release_config()
        by_triple = {target.triple: target for target in config.targets}
        self.assertEqual(
            {triple: spec.runner for triple, spec in by_triple.items()},
            {
                "aarch64-apple-darwin": "macos-latest",
                "aarch64-unknown-linux-gnu": "ubuntu-24.04-arm",
                "x86_64-unknown-linux-gnu": "ubuntu-24.04",
                "x86_64-pc-windows-msvc": "windows-latest",
            },
        )
        self.assertEqual(by_triple["x86_64-pc-windows-msvc"].archive_layout, "flat")
        self.assertEqual(by_triple["x86_64-unknown-linux-gnu"].archive_layout, "nested")

    def test_macos_bundle_declares_accessory_application(self):
        with (ROOT / "Cargo.toml").open("rb") as manifest:
            macos = tomllib.load(manifest)["package"]["metadata"]["bundle"]["macos"]
        fragments = macos.get("info_plist_exts", [])
        contents = "".join((ROOT / path).read_text() for path in fragments)
        metadata = plistlib.loads(
            f'<plist version="1.0"><dict>{contents}</dict></plist>'.encode()
        )
        self.assertIs(metadata.get("LSUIElement"), True)
        self.assertEqual(metadata.get("CFBundleIconName"), "Ropy")

    def test_macos_icon_staging_derives_seamless_layers_from_logo_svg(self):
        icon_mod = load_script_module("build_macos_icon", "scripts/build_macos_icon.py")
        bundle_dir = self.work / "Ropy.icon"
        icon_mod.stage_icon_bundle(ROOT / "assets/logo.svg", bundle_dir)

        spec = json.loads((bundle_dir / "icon.json").read_text(encoding="utf-8"))
        self.assertEqual(spec["supported-platforms"], {"squares": ["macOS"]})
        self.assertEqual(len(spec["fill"]["linear-gradient"]), 2)
        self.assertTrue(
            all(c.startswith("srgb:") for c in spec["fill"]["linear-gradient"])
        )
        # Icon Composer layers groups front-to-back: foreground paper before background.
        self.assertEqual(spec["groups"][0]["layers"][0]["image-name"], "paper.svg")
        self.assertEqual(spec["groups"][1]["layers"][0]["image-name"], "background.svg")
        hidden_appearances = {
            item["appearance"]
            for item in spec["groups"][1]["hidden-specializations"]
            if item.get("value") is True
        }
        self.assertEqual(hidden_appearances, {"dark", "tinted"})

        paper_root = ET.parse(bundle_dir / "Assets/paper.svg").getroot()
        self.assertTrue(
            any(elem.attrib.get("id") == "logo-paper" for elem in paper_root.iter())
        )
        bg_root = ET.parse(bundle_dir / "Assets/background.svg").getroot()
        rects = [
            elem for elem in bg_root.iter() if elem.tag.endswith("}rect") or elem.tag == "rect"
        ]
        self.assertEqual(len(rects), 2)
        self.assertEqual(
            (rects[0].attrib["y"], rects[0].attrib["height"], rects[0].attrib["fill"]),
            ("0", "1024", "url(#teal-bot)"),
        )
        self.assertEqual(
            (rects[1].attrib["y"], rects[1].attrib["height"], rects[1].attrib["fill"]),
            ("0", "522", "url(#teal-top)"),
        )

        broken_svg = self.work / "broken.svg"
        broken_svg.write_text('<svg xmlns="http://www.w3.org/2000/svg"><defs/></svg>')
        with self.assertRaisesRegex(ValueError, "logo-paper"):
            icon_mod.stage_icon_bundle(broken_svg, self.work / "Broken.icon")

    def test_macos_icon_resolves_xcode_26_actool_when_default_is_older(self):
        icon_mod = load_script_module("build_macos_icon", "scripts/build_macos_icon.py")
        apps = self.work / "Applications"
        for name in ("Xcode_16.4.app", "Xcode_26.1.app", "Xcode_26.3.app"):
            (apps / name / "Contents/Developer").mkdir(parents=True)

        self.command(
            "xcrun",
            f"""
if [[ "${{1:-}}" == "actool" && "${{2:-}}" == "--version" ]]; then
    case "${{DEVELOPER_DIR:-}}" in
        *Xcode_26.3.app*) printf '%s' '{actool_version_plist("26.3").replace(chr(10), "")}' ;;
        *Xcode_26.1.app*) printf '%s' '{actool_version_plist("26.1").replace(chr(10), "")}' ;;
        *) printf '%s' '{actool_version_plist("16.4").replace(chr(10), "")}' ;;
    esac
    exit 0
fi
exit 1
""",
        )
        resolved = icon_mod.resolve_actool_env(applications_dir=apps, base_env=self.env)
        self.assertEqual(
            resolved["DEVELOPER_DIR"],
            str(apps / "Xcode_26.3.app/Contents/Developer"),
        )

        old_apps = self.work / "OldApplications"
        (old_apps / "Xcode_16.4.app/Contents/Developer").mkdir(parents=True)
        with self.assertRaisesRegex(RuntimeError, "Xcode 26\\+"):
            icon_mod.resolve_actool_env(applications_dir=old_apps, base_env=self.env)

    def test_bundle_macos_settings_use_supported_schema(self):
        with (ROOT / "Cargo.toml").open("rb") as manifest:
            bundle = tomllib.load(manifest)["package"]["metadata"]["bundle"]
        self.assertNotIn("osx_minimum_system_version", bundle)
        self.assertEqual(bundle["macos"]["minimum_system_version"], "10.15")

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)
        self.bin = self.work / "bin"
        self.bin.mkdir()
        self.env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}")
        self.command("python3", f'exec "{sys.executable}" "$@"\n')
        (self.work / "assets").mkdir()
        shutil.copyfile(ROOT / "assets/logo.svg", self.work / "assets/logo.svg")
        version_xml = actool_version_plist("26.3").replace("\n", "")
        self.command(
            "xcrun",
            f'''
if [[ "${{1:-}}" != "actool" ]]; then
    exit 99
fi
shift
if [[ "${{1:-}}" == "--version" ]]; then
    printf '%s' '{version_xml}'
    exit 0
fi
bundle="$1"
[[ -f "$bundle/icon.json" && -f "$bundle/Assets/paper.svg" && -f "$bundle/Assets/background.svg" ]]
out=""
icon_name="Ropy"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --compile) out="$2"; shift 2 ;;
        --app-icon) icon_name="$2"; shift 2 ;;
        *) shift ;;
    esac
done
printf '%s' "$out" > icon-stage-path
mkdir -p "$out"
printf 'car' > "$out/Assets.car"
printf 'icns' > "$out/$icon_name.icns"
''',
        )

    def require_xz(self):
        real_xz = shutil.which("xz")
        if real_xz is None:
            self.skipTest("xz is not installed")
        return real_xz

    def command(self, name, body):
        path = self.bin / name
        if name == "cargo":
            body = '''if [[ "$1" == metadata ]]; then
printf '{"target_directory":"%s"}\\n' "${BUNDLE_TEST_TARGET_DIR:-$PWD/target}"
exit 0
fi
''' + body
        path.write_text("#!/bin/bash\nset -eu\n" + body)
        path.chmod(0o755)

    def bundle(self, target, *extra_args):
        return subprocess.run(
            ["bash", str(ROOT / "scripts/build_macos_dmg.sh"), *extra_args, target],
            cwd=self.work, env=self.env, capture_output=True, text=True,
        )

    def prepare_release_fixture(self, changelog_text, initial_version="0.1.0", *, with_lockfile=True):
        scripts = self.work / "scripts"
        scripts.mkdir(exist_ok=True)
        shutil.copyfile(ROOT / "scripts/release.py", scripts / "release.py")
        shutil.copyfile(ROOT / "release-targets.toml", self.work / "release-targets.toml")
        (self.work / "LICENSE").write_text("MIT\n")
        (self.work / "README.md").write_text("# Ropy\n")
        manifest = self.work / "Cargo.toml"
        original = (
            f'[package]\nname = "ropy"\nversion = "{initial_version}"\n'
            f'[package.metadata.bundle.bin.ropy]\nversion = "{initial_version}"\n'
        )
        manifest.write_text(original)
        changelog = self.work / "CHANGELOG.md"
        changelog.write_text(changelog_text)
        lockfile = self.work / "Cargo.lock"
        original_lock = f'version = 4\n\n[[package]]\nname = "ropy"\nversion = "{initial_version}"\n'
        if with_lockfile:
            lockfile.write_text(original_lock)
        else:
            lockfile.unlink(missing_ok=True)
        (self.work / "cargo-commands").unlink(missing_ok=True)
        return scripts / "release.py", manifest, original, changelog, lockfile, original_lock

    def run_prepare(self, script, version, *extra_args, env=None):
        return subprocess.run(
            [
                sys.executable,
                str(script),
                "prepare",
                "--version",
                version,
                "--targets-config",
                str(self.work / "release-targets.toml"),
                "--cargo-toml",
                str(self.work / "Cargo.toml"),
                "--changelog",
                str(self.work / "CHANGELOG.md"),
                *extra_args,
            ],
            cwd=self.work,
            env=self.env if env is None else env,
            capture_output=True,
            text=True,
        )

    def test_release_prepare_updates_manifest_lockfile_and_changelog(self):
        initial_changelog = (
            "# Changelog\n\n"
            "## Unreleased\n\n"
            "### Bug fixes\n\n"
            "- Tray menu now restores window focus.\n\n"
            "## [0.1.0] - 2026-01-01\n\n"
            "### New features\n\n"
            "- Add clipboard history.\n"
        )
        script, manifest, _, changelog, lockfile, _ = self.prepare_release_fixture(initial_changelog)
        self.command(
            "cargo",
            '''printf '%s\\n' "$*" >> cargo-commands
[[ "$1" == update ]]
python3 - <<'PY'
from pathlib import Path
Path("Cargo.lock").write_text('version = 4\\n\\n[[package]]\\nname = "ropy"\\nversion = "0.1.1-beta.1"\\n')
PY
''',
        )
        result = self.run_prepare(script, "0.1.1-beta.1")
        self.assertEqual(result.returncode, 0, result.stderr)

        parsed = tomllib.loads(manifest.read_text())
        self.assertEqual(parsed["package"]["version"], "0.1.1-beta.1")
        self.assertEqual(
            parsed["package"]["metadata"]["bundle"]["bin"]["ropy"]["version"],
            "0.1.1-beta.1",
        )
        updated_changelog = changelog.read_text()
        self.assertIn("## Unreleased\n\n## [0.1.1-beta.1] - ", updated_changelog)
        self.assertIn(
            "- Tray menu now restores window focus.\n\n## [0.1.0] - 2026-01-01\n",
            updated_changelog,
        )
        self.assertIn('version = "0.1.1-beta.1"', lockfile.read_text())
        commands = (self.work / "cargo-commands").read_text().splitlines()
        self.assertEqual(
            commands,
            [f"update --offline --package ropy --manifest-path {manifest}"],
        )

        plan = subprocess.run(
            [
                sys.executable,
                str(script),
                "plan",
                "--mode",
                "pr",
                "--targets-config",
                str(self.work / "release-targets.toml"),
                "--cargo-toml",
                str(manifest),
                "--changelog",
                str(changelog),
            ],
            cwd=self.work,
            env=self.env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(plan.returncode, 0, plan.stderr)
        self.assertEqual(json.loads(plan.stdout)["version"], "0.1.1-beta.1")

    def test_release_prepare_rejects_invalid_inputs_without_mutating_files(self):
        valid_changelog = (
            "# Changelog\n\n"
            "## Unreleased\n\n"
            "### Bug fixes\n\n"
            "- Fix startup focus.\n\n"
            "## [0.1.0] - 2026-01-01\n"
        )
        empty_changelog = "# Changelog\n\n## Unreleased\n\n## [0.1.0] - 2026-01-01\n"
        cases = (
            ("v-prefixed version", "v0.1.1", valid_changelog, None, True, False, "bare SemVer"),
            ("empty unreleased", "0.1.1", empty_changelog, None, True, False, "Unreleased"),
            ("missing lockfile", "0.1.1", valid_changelog, None, False, False, "Cargo.lock"),
            ("missing targets config", "0.1.1", valid_changelog, None, True, True, "release-targets.toml"),
            (
                "missing package version",
                "0.1.1",
                valid_changelog,
                '[package]\nname = "ropy"\n\n[package.metadata.bundle.bin.ropy]\nversion = "0.1.0"\n',
                True,
                False,
                "[package]",
            ),
            (
                "missing bundle table",
                "0.1.1",
                valid_changelog,
                '[package]\nname = "ropy"\nversion = "0.1.0"\n\n[workspace.dependencies]\nfoo = { version = "0.1.0" }\n',
                True,
                False,
                "[package.metadata.bundle.bin.ropy]",
            ),
            (
                "missing bundle version",
                "0.1.1",
                valid_changelog,
                '[package]\nname = "ropy"\nversion = "0.1.0"\n\n[package.metadata.bundle.bin.ropy]\nname = "Ropy"\n\n'
                '[workspace.dependencies]\nfoo = { version = "0.1.0" }\n',
                True,
                False,
                "[package.metadata.bundle.bin.ropy]",
            ),
        )
        for label, version, changelog_text, bad_manifest, with_lockfile, remove_targets, expected_err in cases:
            with self.subTest(case=label):
                script, manifest, original, changelog, lockfile, original_lock = (
                    self.prepare_release_fixture(changelog_text, with_lockfile=with_lockfile)
                )
                if bad_manifest is not None:
                    manifest.write_text(bad_manifest)
                    expected_manifest = bad_manifest
                else:
                    expected_manifest = original
                if remove_targets:
                    (self.work / "release-targets.toml").unlink()
                self.command("cargo", 'printf "%s\\n" "$*" >> cargo-commands\nexit 0\n')

                result = self.run_prepare(script, version)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected_err, result.stderr)
                self.assertEqual(manifest.read_text(), expected_manifest)
                self.assertEqual(changelog.read_text(), changelog_text)
                if with_lockfile:
                    self.assertEqual(lockfile.read_text(), original_lock)
                self.assertFalse((self.work / "cargo-commands").exists())

    def test_release_prepare_rolls_back_all_files_when_cargo_update_fails(self):
        initial_changelog = (
            "# Changelog\n\n"
            "## Unreleased\n\n"
            "### Bug fixes\n\n"
            "- Fix startup focus.\n\n"
            "## [0.1.0] - 2026-01-01\n"
        )
        script, manifest, original, changelog, lockfile, original_lock = (
            self.prepare_release_fixture(initial_changelog)
        )
        self.command(
            "cargo",
            'printf "corrupted" > Cargo.lock\necho "offline lock error" >&2\nexit 1\n',
        )
        result = self.run_prepare(script, "0.1.1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("offline lock error", result.stderr)
        self.assertEqual(manifest.read_text(), original)
        self.assertEqual(changelog.read_text(), initial_changelog)
        self.assertEqual(lockfile.read_text(), original_lock)

    def test_release_prepare_preserves_existing_release_section(self):
        precooked = (
            "# Changelog\n\n"
            "## Unreleased\n\n"
            "## [0.1.1] - 2026-02-01\n\n"
            "### Bug fixes\n\n"
            "- Tray menu now restores window focus.\n"
        )
        script, manifest, _, changelog, _, _ = self.prepare_release_fixture(precooked)
        result = self.run_prepare(script, "0.1.1", "--skip-lockfile")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(changelog.read_text(), precooked)
        parsed = tomllib.loads(manifest.read_text())
        self.assertEqual(parsed["package"]["version"], "0.1.1")
        self.assertEqual(
            parsed["package"]["metadata"]["bundle"]["bin"]["ropy"]["version"],
            "0.1.1",
        )

    def test_dmg_builds_locked_then_bundles_exact_prebuilt_binary(self):
        self.require_xz()
        target = "aarch64-apple-darwin"
        self.env["BUNDLE_TEST_TARGET_DIR"] = str(self.work / "custom target")
        self.command("cargo", '''
printf '%s\\n' "$*" >> cargo-commands
if [[ "$1" == build ]]; then
  [[ "$*" == "build --locked --package ropy --release --target aarch64-apple-darwin" ]]
  mkdir -p "$BUNDLE_TEST_TARGET_DIR/aarch64-apple-darwin/release"
  printf fresh > "$BUNDLE_TEST_TARGET_DIR/aarch64-apple-darwin/release/ropy"
  exit 0
fi
[[ "$1" == bundle ]]
while [[ "$1" != --binary-path ]]; do shift; done
[[ "$2" == "$BUNDLE_TEST_TARGET_DIR/aarch64-apple-darwin/release/ropy" ]]
app="$BUNDLE_TEST_TARGET_DIR/aarch64-apple-darwin/release/bundle/osx/Ropy.app"
mkdir -p "$app"
cp "$2" "$app/binary"
''')
        self.command("hdiutil", "exit 0\n")
        result = self.bundle(target)
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = (self.work / "cargo-commands").read_text().splitlines()
        self.assertEqual(len(commands), 2)
        self.assertTrue(commands[0].startswith("build --locked "))
        self.assertTrue(commands[1].startswith("bundle --package ropy "))
        with tarfile.open(self.work / f"target/distrib/ropy-{target}-app.tar.xz") as archive:
            self.assertEqual(archive.extractfile("Ropy.app/binary").read(), b"fresh")

    def test_dmg_locked_build_failure_does_not_bundle(self):
        self.command("cargo", '[[ "$1" == build ]] || exit 99\nexit 7\n')
        result = self.bundle("aarch64-apple-darwin")
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertFalse((self.work / "target/distrib").exists())

    def test_dmg_prebuilt_binary_option_skips_cargo_build_and_writes_custom_output_dir(self):
        self.require_xz()
        target = "aarch64-apple-darwin"
        prebuilt = self.work / "prebuilt-ropy"
        prebuilt.write_bytes(b"shared-executable")
        custom_out = self.work / "custom-distrib"
        self.command("cargo", '''
printf '%s\\n' "$*" >> cargo-commands
if [[ "$1" == build ]]; then
  echo "unexpected cargo build" >&2
  exit 99
fi
[[ "$1" == bundle ]]
while [[ "$1" != --binary-path ]]; do shift; done
app="target/aarch64-apple-darwin/release/bundle/osx/Ropy.app"
mkdir -p "$app/Contents/MacOS"
cp "$2" "$app/Contents/MacOS/ropy"
''')
        self.command("hdiutil", "printf dmg > \"${@: -1}\"\n")
        result = self.bundle(target, "--binary-path", str(prebuilt), "--output-dir", str(custom_out))
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = (self.work / "cargo-commands").read_text().splitlines()
        self.assertEqual(len(commands), 1)
        self.assertTrue(commands[0].startswith("bundle --package ropy "))
        self.assertTrue((custom_out / f"ropy-{target}.dmg").is_file())
        with tarfile.open(custom_out / f"ropy-{target}-app.tar.xz") as archive:
            self.assertEqual(
                archive.extractfile("Ropy.app/Contents/MacOS/ropy").read(),
                b"shared-executable",
            )
        self.assertTrue((custom_out / f"ropy-{target}-app.tar.xz.sha256").is_file())

    def test_dmg_selected_target_ignores_other_architecture(self):
        self.require_xz()
        for target in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
            with self.subTest(target=target):
                other = self.work / "target/stale/release/bundle/osx/Ropy.app"
                other.mkdir(parents=True, exist_ok=True)
                (other / "binary").write_text("wrong architecture")
                self.command("cargo", '''
if [[ "$1" == build ]]; then
  while [[ "$1" != "--target" ]]; do shift; done
  mkdir -p "target/$2/release"
  printf '%s' "$2" > "target/$2/release/ropy"
  exit 0
fi
[[ "$1" == bundle && "$2" == --package && "$3" == ropy ]]
while [[ "$1" != "--target" ]]; do shift; done
bundle="target/$2/release/bundle/osx/Ropy.app"
mkdir -p "$bundle"
printf '%s' "$2" > "$bundle/binary"
''')
                self.command("hdiutil", '''
while [[ "$1" != "-srcfolder" ]]; do shift; done
stage="$2"
[[ "$(readlink "$stage/Applications")" == /Applications ]]
printf '%s' "$stage" > stage-path
cp "$stage/Ropy.app/binary" "${@: -1}"
''')
                result = self.bundle(target)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(
                    (self.work / f"target/distrib/ropy-{target}.dmg").read_text(), target
                )
                self.assertEqual((self.work / "target/bundle/Ropy.icns").read_text(), "icns")
                self.assertEqual(
                    (
                        self.work
                        / f"target/{target}/release/bundle/osx/Ropy.app/Contents/Resources/Assets.car"
                    ).read_text(),
                    "car",
                )
                self.assertFalse(Path((self.work / "icon-stage-path").read_text()).exists())
                self.assertFalse(Path((self.work / "stage-path").read_text()).exists())

    def test_bundle_update_archive_contains_complete_application_and_checksum(self):
        self.command("cargo", '''
if [[ "$1" == build ]]; then
  mkdir -p target/aarch64-apple-darwin/release
  printf binary > target/aarch64-apple-darwin/release/ropy
  exit 0
fi
mkdir -p target/aarch64-apple-darwin/release/bundle/osx/Ropy.app/Contents/MacOS
printf binary > target/aarch64-apple-darwin/release/bundle/osx/Ropy.app/Contents/MacOS/ropy
printf metadata > target/aarch64-apple-darwin/release/bundle/osx/Ropy.app/Contents/Info.plist
''')
        self.command("hdiutil", "exit 0\n")
        # Observe the real compressor, including inherited options that would
        # otherwise change release size or resource use on a developer machine.
        self.env["REAL_XZ"] = self.require_xz()
        self.env["XZ_OPT"] = "-0"
        self.env["XZ_DEFAULTS"] = "-T0"
        self.command("xz", '''
printf '%s\\n' "$*" > xz-args
printf '%s|%s' "${XZ_OPT-unset}" "${XZ_DEFAULTS-unset}" > xz-env
exec "$REAL_XZ" "$@"
''')
        result = self.bundle("aarch64-apple-darwin")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.work / "xz-args").read_text().strip(), "-9 -T1")
        self.assertEqual((self.work / "xz-env").read_text(), "|")
        archive = self.work / "target/distrib/ropy-aarch64-apple-darwin-app.tar.xz"
        with tarfile.open(archive) as payload:
            self.assertEqual(payload.extractfile("Ropy.app/Contents/Info.plist").read(), b"metadata")
            self.assertEqual(payload.extractfile("Ropy.app/Contents/MacOS/ropy").read(), b"binary")
            self.assertEqual(
                payload.extractfile("Ropy.app/Contents/Resources/Assets.car").read(),
                b"car",
            )
        checksum = Path(str(archive) + ".sha256").read_text().split()[0]
        self.assertEqual(checksum, hashlib.sha256(archive.read_bytes()).hexdigest())

    def test_bundle_compression_failure_does_not_publish_checksum(self):
        self.command("cargo", '''
if [[ "$1" == build ]]; then
  mkdir -p target/aarch64-apple-darwin/release
  printf binary > target/aarch64-apple-darwin/release/ropy
  exit 0
fi
mkdir -p target/aarch64-apple-darwin/release/bundle/osx/Ropy.app
printf binary > target/aarch64-apple-darwin/release/bundle/osx/Ropy.app/binary
''')
        self.command("hdiutil", "exit 0\n")
        self.command("xz", 'printf partial\nexit 7\n')
        result = self.bundle("aarch64-apple-darwin")
        self.assertEqual(result.returncode, 7, result.stderr)
        distrib = self.work / "target/distrib"
        self.assertFalse((distrib / "ropy-aarch64-apple-darwin-app.tar.xz").exists())
        self.assertFalse((distrib / "ropy-aarch64-apple-darwin-app.tar.xz.sha256").exists())
        self.assertEqual(list(distrib.glob(".archive.*")), [])

    def test_dmg_custom_target_directory_ignores_stale_default_bundle(self):
        self.require_xz()
        target = "aarch64-apple-darwin"
        stale = self.work / f"target/{target}/release/bundle/osx/Ropy.app"
        stale.mkdir(parents=True)
        (stale / "binary").write_text("old application")
        self.env["BUNDLE_TEST_TARGET_DIR"] = str(self.work / "custom target")
        self.command("cargo", '''
if [[ "$1" == build ]]; then
  while [[ "$1" != "--target" ]]; do shift; done
  mkdir -p "$BUNDLE_TEST_TARGET_DIR/$2/release"
  printf 'current application' > "$BUNDLE_TEST_TARGET_DIR/$2/release/ropy"
  exit 0
fi
while [[ "$1" != "--target" ]]; do shift; done
bundle="$BUNDLE_TEST_TARGET_DIR/$2/release/bundle/osx/Ropy.app"
mkdir -p "$bundle"
printf 'current application' > "$bundle/binary"
''')
        self.command("hdiutil", '''
while [[ "$1" != "-srcfolder" ]]; do shift; done
cp "$2/Ropy.app/binary" "${@: -1}"
''')
        result = self.bundle(target)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            (self.work / f"target/distrib/ropy-{target}.dmg").read_text(),
            "current application",
        )
        with tarfile.open(self.work / f"target/distrib/ropy-{target}-app.tar.xz") as archive:
            self.assertEqual(archive.extractfile("Ropy.app/binary").read(), b"current application")

    def test_dmg_missing_bundle_fails_without_using_stale_output(self):
        other = self.work / "target/stale/release/bundle/osx/Ropy.app"
        other.mkdir(parents=True)
        self.command("cargo", '''
if [[ "$1" == build ]]; then
  mkdir -p target/aarch64-apple-darwin/release
  printf binary > target/aarch64-apple-darwin/release/ropy
fi
exit 0
''')
        result = self.bundle("aarch64-apple-darwin")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Ropy.app", result.stderr)

    def test_dmg_image_failure_removes_staging_directory(self):
        self.command("cargo", '''
if [[ "$1" == build ]]; then
  mkdir -p target/aarch64-apple-darwin/release
  printf binary > target/aarch64-apple-darwin/release/ropy
  exit 0
fi
mkdir -p target/aarch64-apple-darwin/release/bundle/osx/Ropy.app
''')
        self.command("hdiutil", '''
while [[ "$1" != "-srcfolder" ]]; do shift; done
printf '%s' "$2" > stage-path
exit 7
''')
        result = self.bundle("aarch64-apple-darwin")
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertFalse(Path((self.work / "stage-path").read_text()).exists())

    def test_dmg_signal_interruption_cleans_up_staging_directory(self):
        self.command("cargo", '''
if [[ "$1" == build ]]; then
  mkdir -p target/aarch64-apple-darwin/release
  printf binary > target/aarch64-apple-darwin/release/ropy
  exit 0
fi
mkdir -p target/aarch64-apple-darwin/release/bundle/osx/Ropy.app
''')
        self.command("hdiutil", '''
while [[ "$1" != "-srcfolder" ]]; do shift; done
printf '%s' "$2" > stage-path
: > stage-ready
sleep 30
''')
        for sig, expected_exit in ((signal.SIGTERM, 143), (signal.SIGINT, 130)):
            with self.subTest(signal=sig.name):
                (self.work / "stage-path").unlink(missing_ok=True)
                (self.work / "stage-ready").unlink(missing_ok=True)
                process = subprocess.Popen(
                    ["bash", str(ROOT / "scripts/build_macos_dmg.sh"), "aarch64-apple-darwin"],
                    cwd=self.work,
                    env=self.env,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    start_new_session=True,
                )
                try:
                    deadline = time.monotonic() + 5
                    while not (self.work / "stage-ready").exists():
                        if process.poll() is not None:
                            _, stderr = process.communicate(timeout=5)
                            self.fail(f"script exited before staging ({process.returncode}): {stderr}")
                        if time.monotonic() > deadline:
                            self.fail("timed out waiting for staging directory")
                        time.sleep(0.02)
                    stage_dir = Path((self.work / "stage-path").read_text())
                    self.assertTrue(stage_dir.is_dir())
                    os.killpg(process.pid, sig)
                    _, stderr = process.communicate(timeout=5)
                    self.assertEqual(process.returncode, expected_exit, stderr)
                    self.assertFalse(stage_dir.exists())
                finally:
                    if process.poll() is None:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=5)

    def test_release_manifest_preserves_updater_contract_and_rejects_broken_assets(self):
        release_mod = load_script_module("release", "scripts/release.py")
        config = release_mod.load_release_config()
        expected = config.expected_updater_assets()
        for name in expected:
            if not name.endswith(".sha256"):
                archive = self.work / name
                archive.write_bytes(f"payload-{name}".encode("utf-8"))
                release_mod.write_checksum_file(archive)
        (self.work / "ropy-aarch64-apple-darwin.dmg").write_bytes(b"dmg")

        manifest = release_mod.build_release_manifest(
            config,
            self.work,
            "weihyo/ropy",
            "0.8.0-rc.1",
            'Release "notes"\n第二行',
            prerelease=True,
        )
        self.assertEqual(manifest["tag_name"], "0.8.0-rc.1")
        self.assertEqual(manifest["body"], 'Release "notes"\n第二行')
        self.assertFalse(manifest["draft"])
        self.assertTrue(manifest["prerelease"])
        self.assertEqual([asset["name"] for asset in manifest["assets"]], list(expected))
        for asset in manifest["assets"]:
            self.assertEqual(asset["size"], (self.work / asset["name"]).stat().st_size)
            self.assertEqual(
                asset["browser_download_url"],
                f"https://github.com/weihyo/ropy/releases/download/0.8.0-rc.1/{asset['name']}",
            )

        # Missing checksum, empty archive, or mismatched checksum must fail closed.
        win_sha = self.work / "ropy-x86_64-pc-windows-msvc.zip.sha256"
        saved_sha = win_sha.read_text()
        win_sha.unlink()
        with self.assertRaisesRegex(ValueError, "Missing updater asset"):
            release_mod.build_release_manifest(
                config, self.work, "weihyo/ropy", "0.8.0", "notes", prerelease=False
            )

        win_sha.write_text(f"{'0' * 64}  ropy-x86_64-pc-windows-msvc.zip\n")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            release_mod.build_release_manifest(
                config, self.work, "weihyo/ropy", "0.8.0", "notes", prerelease=False
            )

        win_sha.write_text(saved_sha)
        (self.work / "ropy-x86_64-pc-windows-msvc.zip").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "Empty updater asset"):
            release_mod.build_release_manifest(
                config, self.work, "weihyo/ropy", "0.8.0", "notes", prerelease=False
            )


if __name__ == "__main__":
    unittest.main()
