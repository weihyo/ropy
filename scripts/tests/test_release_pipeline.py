"""Behavioral tests for scripts/release.py and release workflow contracts."""

from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import lzma
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[2]


def load_release_module():
    spec = importlib.util.spec_from_file_location("release", ROOT / "scripts/release.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["release"] = module
    spec.loader.exec_module(module)
    return module


def synthetic_binary(target: str, payload: bytes = b"ropy-fixture") -> bytes:
    """Create a minimal valid single-architecture binary header for `target`."""
    if target == "aarch64-apple-darwin":
        return struct.pack("<II", 0xFEEDFACF, 0x0100000C) + payload
    if target == "x86_64-apple-darwin":
        return struct.pack("<II", 0xFEEDFACF, 0x01000007) + payload
    if target == "aarch64-unknown-linux-gnu":
        header = bytearray(64)
        header[0:4] = b"\x7fELF"
        header[4] = 2
        header[5] = 1
        struct.pack_into("<H", header, 18, 0xB7)
        return bytes(header) + payload
    if target == "x86_64-unknown-linux-gnu":
        header = bytearray(64)
        header[0:4] = b"\x7fELF"
        header[4] = 2
        header[5] = 1
        struct.pack_into("<H", header, 18, 0x3E)
        return bytes(header) + payload
    if target == "x86_64-pc-windows-msvc":
        header = bytearray(0x80)
        header[0:2] = b"MZ"
        struct.pack_into("<I", header, 0x3C, 0x40)
        header[0x40:0x44] = b"PE\x00\x00"
        struct.pack_into("<H", header, 0x44, 0x8664)
        return bytes(header) + payload
    raise ValueError(f"Unsupported fixture target: {target}")


def synthetic_pe_with_imports(dll_names: list[str]) -> bytes:
    """Create a minimal PE32+ AMD64 binary with an Import Directory listing `dll_names`."""
    pe_off = 0x80
    opt_size = 0xF0  # PE32+ optional header with 16 data directories
    sec_off = pe_off + 24 + opt_size
    sec_raw_off = 0x200
    sec_rva = 0x1000

    # Build .idata section: (len(dll_names) + 1) * 20-byte descriptors + NUL-terminated names.
    desc_bytes_len = (len(dll_names) + 1) * 20
    name_rvas: list[int] = []
    strings = bytearray()
    for dll in dll_names:
        name_rvas.append(sec_rva + desc_bytes_len + len(strings))
        strings.extend(dll.encode("ascii") + b"\x00")

    idata = bytearray()
    for name_rva in name_rvas:
        idata.extend(struct.pack("<IIIII", 0, 0, 0, name_rva, 0))
    idata.extend(b"\x00" * 20)
    idata.extend(strings)

    buf = bytearray(sec_raw_off + len(idata))
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, pe_off)
    buf[pe_off : pe_off + 4] = b"PE\x00\x00"
    struct.pack_into("<H", buf, pe_off + 4, 0x8664)  # AMD64
    struct.pack_into("<H", buf, pe_off + 6, 1)  # NumberOfSections
    struct.pack_into("<H", buf, pe_off + 20, opt_size)
    opt_off = pe_off + 24
    struct.pack_into("<H", buf, opt_off, 0x20B)  # PE32+
    # DataDirectory[1] = Import Table (offset 112 + 8 = 120 inside PE32+ optional header)
    struct.pack_into("<II", buf, opt_off + 120, sec_rva, desc_bytes_len)
    # Section header for .idata
    buf[sec_off : sec_off + 6] = b".idata"
    struct.pack_into("<IIII", buf, sec_off + 8, len(idata), sec_rva, len(idata), sec_raw_off)
    buf[sec_raw_off:] = idata
    return bytes(buf)


def init_git_repo(repo: Path, *, tag: str | None = None) -> str:
    """Create a minimal git repo with committed Cargo/docs/CHANGELOG and return HEAD SHA."""
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=repo, check=True)
    subprocess.run(["git", "config", "user.name", "Ropy Test"], cwd=repo, check=True)
    subprocess.run(["git", "config", "user.email", "test@ropy.invalid"], cwd=repo, check=True)
    subprocess.run(["git", "add", "."], cwd=repo, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "Initial"], cwd=repo, check=True)
    if tag is not None:
        subprocess.run(["git", "tag", "-a", tag, "-m", f"Release {tag}"], cwd=repo, check=True)
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()


def write_macos_app_archive(path: Path, binary_bytes: bytes) -> None:
    with lzma.open(path, "wb", preset=1) as xz_stream:
        with tarfile.open(fileobj=xz_stream, mode="w") as tar:
            for d in (
                "Ropy.app",
                "Ropy.app/Contents",
                "Ropy.app/Contents/MacOS",
                "Ropy.app/Contents/Resources",
            ):
                info = tarfile.TarInfo(d)
                info.type = tarfile.DIRTYPE
                info.mode = 0o755
                tar.addfile(info)
            for name, content, mode in (
                ("Ropy.app/Contents/Info.plist", b"<plist/>", 0o644),
                ("Ropy.app/Contents/MacOS/ropy", binary_bytes, 0o755),
                ("Ropy.app/Contents/Resources/Assets.car", b"car", 0o644),
            ):
                info = tarfile.TarInfo(name)
                info.size = len(content)
                info.mode = mode
                tar.addfile(info, io.BytesIO(content))


class ReleasePipelineTests(unittest.TestCase):
    def setUp(self):
        self.mod = load_release_module()
        self.config = self.mod.load_release_config()
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)

    def write_repo_fixture(self, *, version: str = "0.8.1-rc.1", changelog_body: str = "- Fix update flow."):
        repo = self.work / "repo"
        repo.mkdir(exist_ok=True)
        shutil.copyfile(ROOT / "release-targets.toml", repo / "release-targets.toml")
        (repo / "LICENSE").write_text("MIT\n", encoding="utf-8")
        (repo / "README.md").write_text("# Ropy\n", encoding="utf-8")
        (repo / "Cargo.toml").write_text(
            f'[package]\nname = "ropy"\nversion = "{version}"\n\n'
            f'[package.metadata.bundle.bin.ropy]\nversion = "{version}"\n',
            encoding="utf-8",
        )
        changelog = "# Changelog\n\n## Unreleased\n\n"
        if changelog_body:
            changelog += f"## [{version}] - 2026-12-22\n\n### Bug fixes\n\n{changelog_body}\n"
        (repo / "CHANGELOG.md").write_text(changelog, encoding="utf-8")
        return repo

    def test_config_derives_exact_16_release_assets_and_rejects_invalid_tables(self):
        release_assets = self.config.expected_release_assets()
        updater_assets = self.config.expected_updater_assets()
        self.assertEqual(len(release_assets), 16)
        self.assertEqual(len(updater_assets), 10)
        self.assertNotIn("dist-manifest.json", release_assets)
        self.assertEqual(
            self.config.expected_checksum_sum_members(),
            (
                "ropy-aarch64-apple-darwin.tar.xz",
                "ropy-aarch64-unknown-linux-gnu.tar.xz",
                "ropy-x86_64-unknown-linux-gnu.tar.xz",
                "ropy-x86_64-pc-windows-msvc.zip",
                "source.tar.gz",
            ),
        )

        # Duplicate target must fail validation rather than silently shrinking the matrix.
        bad_dup = self.work / "dup.toml"
        bad_dup.write_text(
            (ROOT / "release-targets.toml").read_text(encoding="utf-8")
            + '\n[[targets]]\ntriple = "x86_64-unknown-linux-gnu"\nrunner = "ubuntu-24.04"\n'
            'archive_format = "tar.xz"\narchive_layout = "nested"\nbinary = "ropy"\n',
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "Duplicate target"):
            self.mod.load_release_config(bad_dup)

        # Windows target with tar.xz format must fail validation.
        bad_win = self.work / "bad-win.toml"
        bad_win.write_text(
            (ROOT / "release-targets.toml")
            .read_text(encoding="utf-8")
            .replace('archive_format = "zip"', 'archive_format = "tar.xz"'),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "Windows target"):
            self.mod.load_release_config(bad_win)

    def test_undated_changelog_heading_keeps_first_bullet(self):
        changelog = self.work / "CHANGELOG.md"
        entries = "- First fix\n- Second fix"
        changelog.write_text(f"## [1.0.0]\n\n{entries}\n\n## [0.9.0]\n", encoding="utf-8")
        section = self.mod.extract_changelog_section(changelog, "1.0.0")
        self.assertIsNone(section.date)
        self.assertEqual(section.title, "1.0.0")
        self.assertEqual(section.body, entries)

    def test_plan_modes_enforce_version_tag_changelog_and_desktop_test_matrix(self):
        # PR mode succeeds without a release section in CHANGELOG.md.
        repo = self.write_repo_fixture(version="0.8.1", changelog_body="")
        head = init_git_repo(repo)
        pr_out = self.work / "pr-out.txt"
        result = subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/release.py"),
                "plan",
                "--mode",
                "pr",
                "--targets-config",
                str(repo / "release-targets.toml"),
                "--cargo-toml",
                str(repo / "Cargo.toml"),
                "--changelog",
                str(repo / "CHANGELOG.md"),
                "--repo-root",
                str(repo),
                "--github-output",
                str(pr_out),
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("version=0.8.1", pr_out.read_text())

        # Desktop-test default mode selects 2 targets without requiring a changelog section.
        dt_default = subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/release.py"),
                "plan",
                "--mode",
                "desktop-test",
                "--targets-config",
                str(repo / "release-targets.toml"),
                "--cargo-toml",
                str(repo / "Cargo.toml"),
                "--changelog",
                str(repo / "CHANGELOG.md"),
                "--repo-root",
                str(repo),
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(dt_default.returncode, 0, dt_default.stderr)
        self.assertEqual(
            json.loads(dt_default.stdout)["targets"],
            ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"],
        )

        # Full desktop-test rehearsal requires a matching changelog section.
        dt_full_missing = subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/release.py"),
                "plan",
                "--mode",
                "desktop-test",
                "--full",
                "--targets-config",
                str(repo / "release-targets.toml"),
                "--cargo-toml",
                str(repo / "Cargo.toml"),
                "--changelog",
                str(repo / "CHANGELOG.md"),
                "--repo-root",
                str(repo),
            ],
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(dt_full_missing.returncode, 0)
        self.assertIn("no section for version 0.8.1", dt_full_missing.stderr)

        (repo / "CHANGELOG.md").write_text("## [0.8.1] - 2026-12-22\n\n- Stable note.\n")
        rehearsal_out = self.work / "rehearsal-out.txt"
        rehearsal = subprocess.run(
            [*dt_full_missing.args, "--github-output", str(rehearsal_out)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(rehearsal.returncode, 0, rehearsal.stderr)
        self.assertIn("tag=v0.8.1", rehearsal_out.read_text().splitlines())

        # An annotated prerelease tag must match the package version and the triggering commit.
        pre_repo = self.work / "pre-repo"
        pre_repo.mkdir()
        shutil.copyfile(ROOT / "release-targets.toml", pre_repo / "release-targets.toml")
        (pre_repo / "LICENSE").write_text("MIT\n")
        (pre_repo / "README.md").write_text("# Ropy\n")
        (pre_repo / "Cargo.toml").write_text(
            '[package]\nname = "ropy"\nversion = "0.8.1-rc.1"\n\n'
            '[package.metadata.bundle.bin.ropy]\nversion = "0.8.1-rc.1"\n'
        )
        (pre_repo / "CHANGELOG.md").write_text(
            "# Changelog\n\n## Unreleased\n\n## [0.8.1-rc.1] - 2026-12-22\n\n- RC note.\n"
        )
        pre_sha = init_git_repo(pre_repo, tag="v0.8.1-rc.1")

        tag_out = self.work / "tag-out.txt"
        ok = subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/release.py"),
                "plan",
                "--mode",
                "tag",
                "--tag",
                "v0.8.1-rc.1",
                "--expected-sha",
                pre_sha,
                "--targets-config",
                str(pre_repo / "release-targets.toml"),
                "--cargo-toml",
                str(pre_repo / "Cargo.toml"),
                "--changelog",
                str(pre_repo / "CHANGELOG.md"),
                "--repo-root",
                str(pre_repo),
                "--github-output",
                str(tag_out),
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(ok.returncode, 0, ok.stderr)
        payload = json.loads(ok.stdout)
        self.assertTrue(payload["prerelease"])
        self.assertEqual(payload["tag"], "v0.8.1-rc.1")
        self.assertEqual(payload["version"], "0.8.1-rc.1")
        self.assertEqual(payload["title"], "0.8.1-rc.1 - 2026-12-22")
        self.assertEqual(payload["revision"], pre_sha)

        for bad_tag, expected_sha, expected_err in (
            ("0.8.1-rc.1", pre_sha, "expected 'v0.8.1-rc.1'"),
            ("V0.8.1-rc.1", pre_sha, "expected 'v0.8.1-rc.1'"),
            ("vv0.8.1-rc.1", pre_sha, "expected 'v0.8.1-rc.1'"),
            ("v0.8.2", pre_sha, "does not match Cargo.toml"),
            ("v0.8.1-rc.1", head, "does not match expected SHA"),
        ):
            with self.subTest(bad_tag=bad_tag, expected_sha=expected_sha):
                bad = subprocess.run(
                    [
                        sys.executable,
                        str(ROOT / "scripts/release.py"),
                        "plan",
                        "--mode",
                        "tag",
                        "--tag",
                        bad_tag,
                        "--expected-sha",
                        expected_sha,
                        "--targets-config",
                        str(pre_repo / "release-targets.toml"),
                        "--cargo-toml",
                        str(pre_repo / "Cargo.toml"),
                        "--changelog",
                        str(pre_repo / "CHANGELOG.md"),
                        "--repo-root",
                        str(pre_repo),
                    ],
                    capture_output=True,
                    text=True,
                )
                self.assertNotEqual(bad.returncode, 0)
                self.assertIn(expected_err, bad.stderr)

    def test_binary_architecture_and_archive_layout_verification(self):
        repo = self.write_repo_fixture(version="0.8.1")
        out_dir = self.work / "archives"

        # Valid synthetic headers pass for all four targets; swapped architectures fail.
        for target in self.config.targets:
            exe = self.work / f"bin-{target.triple}"
            exe.write_bytes(synthetic_binary(target.triple))
            self.mod.verify_binary_architecture(exe, target.triple)
            archive, checksum = self.mod.create_standalone_archive(
                target, exe, repo, self.config.package_name, self.config.docs, out_dir
            )
            digest = self.mod.verify_standalone_archive(
                archive,
                target,
                self.config.package_name,
                self.config.docs,
                expected_binary_sha256=self.mod.sha256_file(exe),
            )
            self.assertEqual(digest, self.mod.sha256_file(exe))
            self.mod.verify_checksum_file(checksum, archive)

        # Windows ZIP must be strictly flat with Deflate compression.
        win_zip = out_dir / "ropy-x86_64-pc-windows-msvc.zip"
        with zipfile.ZipFile(win_zip) as zf:
            self.assertEqual(
                sorted(zf.namelist()),
                ["CHANGELOG.md", "LICENSE", "README.md", "ropy.exe"],
            )
            self.assertTrue(
                all(info.compress_type == zipfile.ZIP_DEFLATED for info in zf.infolist())
            )

        # Linux tarball must unpack into ropy-x86_64-unknown-linux-gnu/ with mode 0755 on ropy.
        linux_tar = out_dir / "ropy-x86_64-unknown-linux-gnu.tar.xz"
        with tarfile.open(linux_tar, "r:xz") as tar:
            files = {m.name: m.mode & 0o777 for m in tar.getmembers() if m.isreg()}
            self.assertEqual(
                set(files.keys()),
                {
                    "ropy-x86_64-unknown-linux-gnu/CHANGELOG.md",
                    "ropy-x86_64-unknown-linux-gnu/LICENSE",
                    "ropy-x86_64-unknown-linux-gnu/README.md",
                    "ropy-x86_64-unknown-linux-gnu/ropy",
                },
            )
            self.assertEqual(files["ropy-x86_64-unknown-linux-gnu/ropy"], 0o755)

        # Reject wrong architecture header (e.g. Intel Mach-O when ARM64 is expected).
        wrong_arch = self.work / "x86-bin"
        wrong_arch.write_bytes(synthetic_binary("x86_64-apple-darwin"))
        with self.assertRaisesRegex(ValueError, "Mach-O aarch64-apple-darwin"):
            self.mod.verify_binary_architecture(wrong_arch, "aarch64-apple-darwin")

        # Reject symlink inside tar.xz and nested Windows ZIP.
        bad_tar = self.work / "symlink.tar.xz"
        with lzma.open(bad_tar, "wb", preset=1) as xz_stream:
            with tarfile.open(fileobj=xz_stream, mode="w") as tar:
                link = tarfile.TarInfo("ropy-x86_64-unknown-linux-gnu/ropy")
                link.type = tarfile.SYMTYPE
                link.linkname = "/etc/passwd"
                tar.addfile(link)
        with self.assertRaisesRegex(ValueError, "Unsupported tar entry type"):
            self.mod.verify_standalone_archive(
                bad_tar,
                self.config.target_by_triple("x86_64-unknown-linux-gnu"),
                "ropy",
                self.config.docs,
            )

        bad_win_zip = self.work / "nested.zip"
        with zipfile.ZipFile(bad_win_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for name in ("ropy.exe", *self.config.docs):
                zf.writestr(f"ropy-x86_64-pc-windows-msvc/{name}", b"data")
        with self.assertRaisesRegex(ValueError, "Archive member mismatch"):
            self.mod.verify_standalone_archive(
                bad_win_zip,
                self.config.target_by_triple("x86_64-pc-windows-msvc"),
                "ropy",
                self.config.docs,
            )

        # Reject symlink inside ZIP.
        symlink_zip = self.work / "symlink.zip"
        with zipfile.ZipFile(symlink_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            info = zipfile.ZipInfo("ropy.exe")
            info.external_attr = (stat.S_IFLNK | 0o777) << 16
            zf.writestr(info, b"/bin/sh")
        with self.assertRaisesRegex(ValueError, "Symlink entry"):
            self.mod.verify_standalone_archive(
                symlink_zip,
                self.config.target_by_triple("x86_64-pc-windows-msvc"),
                "ropy",
                self.config.docs,
            )

    def _stage_all_targets(self, repo: Path, revision: str, *, dir_prefix: str = "release-target-") -> Path:
        staged_root = self.work / "staged"
        staged_root.mkdir(exist_ok=True)
        for target in self.config.targets:
            stage = staged_root / f"{dir_prefix}{target.triple}"
            stage.mkdir()
            exe_bytes = synthetic_binary(target.triple, f"bin-{target.triple}".encode("utf-8"))
            exe_path = self.work / f"built-{target.triple}"
            exe_path.write_bytes(exe_bytes)
            binary_sha = hashlib.sha256(exe_bytes).hexdigest()

            self.mod.create_standalone_archive(
                target, exe_path, repo, self.config.package_name, self.config.docs, stage
            )
            if target.macos_bundle:
                app_archive = stage / target.macos_app_archive(self.config.package_name)
                write_macos_app_archive(app_archive, exe_bytes)
                self.mod.write_checksum_file(app_archive)
                dmg = stage / target.macos_dmg(self.config.package_name)
                dmg.write_bytes(f"dmg-{target.triple}".encode("utf-8"))

            expected_files = target.output_files(self.config.package_name)
            files_meta = {
                name: {
                    "size": (stage / name).stat().st_size,
                    "sha256": self.mod.sha256_file(stage / name),
                }
                for name in expected_files
            }
            (stage / f"target-manifest-{target.triple}.json").write_text(
                json.dumps(
                    {
                        "schema_version": 1,
                        "target": target.triple,
                        "revision": revision,
                        "binary_sha256": binary_sha,
                        "files": files_meta,
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )
        return staged_root

    def test_mise_release_plan_requires_the_checked_out_version_and_revision(self):
        repo = self.write_repo_fixture()
        revision = init_git_repo(repo)
        plan = self.work / "plan.json"
        args = self.mod.parse_args([
            "plan", "--mode", "mise", "--repo-root", str(repo),
            "--cargo-toml", str(repo / "Cargo.toml"),
        ])
        env = {"RELEASE_PLAN": str(plan), "RELEASE_VERSION": "0.8.1-rc.1", "RELEASE_REVISION": revision}
        with patch.dict(os.environ, env):
            self.mod.cmd_plan(args)
            self.assertEqual(json.loads(plan.read_bytes()), [
                {"runner": target.runner, "target": target.triple} for target in self.config.targets
            ])
            for key in ("RELEASE_VERSION", "RELEASE_REVISION"):
                with patch.dict(os.environ, {key: "wrong"}), self.assertRaises(ValueError):
                    self.mod.cmd_plan(args)

    def test_mise_build_and_package_use_the_same_binary_once(self):
        repo = self.write_repo_fixture()
        revision = init_git_repo(repo)
        triple = "x86_64-unknown-linux-gnu"
        binary = self.work / "cargo-reported"
        binary.write_bytes(synthetic_binary(triple))
        stage = self.work / "stage"
        stage.mkdir()
        env = {"RELEASE_TARGET": triple, "RELEASE_DIR": str(stage),
               "RELEASE_VERSION": "0.8.1-rc.1", "RELEASE_REVISION": revision}
        with (
            patch.dict(os.environ, env),
            patch.object(self.mod, "prepare_builder"),
            patch.object(self.mod, "build_release_binary", return_value=binary) as build,
            patch.object(self.mod, "inspect_dynamic_linkage", return_value=""),
            patch.object(self.mod, "verify_packed_relative_relocations"),
        ):
            def run(command):
                self.mod.cmd_target_task(self.mod.parse_args([command, "--repo-root", str(repo)]))

            run("build")
            run("package-staged")
            run("verify")
            build.assert_called_once()
            self.assertEqual(build.call_args.kwargs["rustflags"], self.config.target_by_triple(triple).rustflags)
            next(stage.glob("*.tar.xz")).write_bytes(b"modified")
            with self.assertRaisesRegex(ValueError, "integrity"):
                run("verify")
            binary.write_bytes(b"changed after build")
            with self.assertRaisesRegex(ValueError, "binary"):
                run("package-staged")

    def test_mise_assembly_checks_the_workflow_manifest_before_copying(self):
        repo = self.write_repo_fixture()
        revision = init_git_repo(repo)
        staged = self._stage_all_targets(repo, revision, dir_prefix="")
        files = [
            {"path": path.relative_to(staged).as_posix(), "sha256": self.mod.sha256_file(path)}
            for target in self.config.targets for path in sorted((staged / target.triple).iterdir())
        ]
        manifest = staged / "manifest.json"
        manifest.write_text(json.dumps({
            "revision": revision, "version": "0.8.1-rc.1", "artifacts": files,
        }), encoding="utf-8")
        digest = self.mod.sha256_file(manifest)

        def assemble(checksum):
            return self.mod.assemble_release(
                self.config, staged, self.work / "output", version="0.8.1-rc.1",
                tag="v0.8.1-rc.1", repository="weihyo/ropy", revision=revision,
                prerelease=True, changelog_path=repo / "CHANGELOG.md", repo_root=repo,
                manifest_sha256=checksum,
            )

        with self.assertRaisesRegex(ValueError, "manifest"):
            assemble("0" * 64)
        extra = staged / ".unexpected"
        extra.touch()
        with self.assertRaisesRegex(ValueError, "manifest"):
            assemble(digest)
        extra.unlink()
        asset = staged / files[0]["path"]
        original = asset.read_bytes()
        asset.unlink()
        with self.assertRaisesRegex(ValueError, "manifest"):
            assemble(digest)
        asset.write_bytes(b"corrupt")
        with self.assertRaisesRegex(ValueError, "manifest"):
            assemble(digest)
        asset.write_bytes(original)
        self.assertEqual(len(assemble(digest)["assets"]), 16)

    def test_assemble_builds_complete_16_assets_and_rejects_tampering(self):
        repo = self.write_repo_fixture(version="0.8.1-rc.1")
        revision = init_git_repo(repo, tag="v0.8.1-rc.1")
        staged_root = self._stage_all_targets(repo, revision)

        out_dir = self.work / "assembled"
        meta_path = self.work / "release-metadata.json"
        notes_path = self.work / "release-notes.md"
        metadata = self.mod.assemble_release(
            self.config,
            staged_root,
            out_dir,
            version="0.8.1-rc.1",
            tag="v0.8.1-rc.1",
            repository="weihyo/ropy",
            revision=revision,
            prerelease=True,
            dir_prefix="release-target-",
            changelog_path=repo / "CHANGELOG.md",
            repo_root=repo,
            metadata_output=meta_path,
            notes_output=notes_path,
        )

        self.assertEqual(len(metadata["assets"]), 16)
        self.assertEqual(metadata["title"], "0.8.1-rc.1 - 2026-12-22")
        self.assertEqual(
            sorted(p.name for p in out_dir.iterdir()),
            list(self.config.expected_release_assets()),
        )
        # Verify source.tar.gz prefix matches ropy-<version>/.
        with tarfile.open(out_dir / "source.tar.gz", "r:gz") as tar:
            file_names = [member.name for member in tar.getmembers() if member.isreg()]
            self.assertTrue(
                file_names and all(name.startswith("ropy-0.8.1-rc.1/") for name in file_names)
            )
            self.assertIn("ropy-0.8.1-rc.1/Cargo.toml", file_names)
        # Verify sha256.sum covers the 4 standalone archives + source.tar.gz.
        sum_lines = (out_dir / "sha256.sum").read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(sum_lines), 5)
        self.assertEqual(
            [line.split("  ", 1)[1] for line in sum_lines],
            list(self.config.expected_checksum_sum_members()),
        )
        # Verify latest.json has 10 updater assets, explicit draft/prerelease flags, and clean changelog body.
        latest = json.loads((out_dir / "latest.json").read_text(encoding="utf-8"))
        self.assertEqual(latest["tag_name"], "v0.8.1-rc.1")
        for asset in latest["assets"]:
            self.assertIn(f"/download/v0.8.1-rc.1/{asset['name']}", asset["browser_download_url"])
        self.assertFalse(latest["draft"])
        self.assertTrue(latest["prerelease"])
        self.assertNotIn("## Download ropy", latest["body"])
        self.assertEqual(len(latest["assets"]), 10)
        # Verify bench-sizes.json records all 6 platform packages (4 standalone + 1 app + 1 dmg).
        sizes = json.loads((out_dir / "bench-sizes.json").read_text(encoding="utf-8"))
        self.assertEqual(len(sizes["artifacts"]), 6)

        # Reject missing target directory.
        broken_staged = self.work / "staged-missing"
        shutil.copytree(staged_root, broken_staged)
        shutil.rmtree(broken_staged / "release-target-x86_64-pc-windows-msvc")
        with self.assertRaisesRegex(ValueError, "Staged target directories mismatch"):
            self.mod.assemble_release(
                self.config,
                broken_staged,
                self.work / "out-missing",
                version="0.8.1-rc.1",
                tag="v0.8.1-rc.1",
                repository="weihyo/ropy",
                revision=revision,
                prerelease=True,
                dir_prefix="release-target-",
                changelog_path=repo / "CHANGELOG.md",
                repo_root=repo,
            )

        # Reject revision mismatch in one target manifest.
        mismatch_staged = self.work / "staged-rev"
        shutil.copytree(staged_root, mismatch_staged)
        mpath = mismatch_staged / "release-target-x86_64-unknown-linux-gnu/target-manifest-x86_64-unknown-linux-gnu.json"
        mdata = json.loads(mpath.read_text())
        mdata["revision"] = "f" * 40
        mpath.write_text(json.dumps(mdata))
        with self.assertRaisesRegex(ValueError, "revision mismatch"):
            self.mod.assemble_release(
                self.config,
                mismatch_staged,
                self.work / "out-rev",
                version="0.8.1-rc.1",
                tag="v0.8.1-rc.1",
                repository="weihyo/ropy",
                revision=revision,
                prerelease=True,
                dir_prefix="release-target-",
                changelog_path=repo / "CHANGELOG.md",
                repo_root=repo,
            )

    def _prepare_assembled_for_publish(self):
        repo = self.write_repo_fixture(version="0.8.1-rc.1")
        revision = init_git_repo(repo, tag="v0.8.1-rc.1")
        staged_root = self._stage_all_targets(repo, revision)
        assets_dir = self.work / "pub-assets"
        meta_path = self.work / "pub-meta.json"
        notes_path = self.work / "pub-notes.md"
        metadata = self.mod.assemble_release(
            self.config,
            staged_root,
            assets_dir,
            version="0.8.1-rc.1",
            tag="v0.8.1-rc.1",
            repository="weihyo/ropy",
            revision=revision,
            prerelease=True,
            dir_prefix="release-target-",
            changelog_path=repo / "CHANGELOG.md",
            repo_root=repo,
            metadata_output=meta_path,
            notes_output=notes_path,
        )
        return repo, revision, assets_dir, meta_path, notes_path, metadata

    def test_publish_fresh_draft_and_resumed_draft_and_refusals(self):
        repo, revision, assets_dir, meta_path, notes_path, metadata = self._prepare_assembled_for_publish()
        notes_body = notes_path.read_text(encoding="utf-8")

        def make_remote_asset(name: str, *, state: str = "uploaded", digest_override: str | None = None):
            info = metadata["assets"][name]
            return {
                "name": name,
                "state": state,
                "size": info["size"],
                "digest": digest_override or f"sha256:{info['sha256']}",
            }

        # 1. Fresh draft creation uploads all 16 assets and publishes by numeric ID.
        state = {"releases": [], "uploaded": [], "patched": []}

        def fresh_runner(cmd):
            if cmd[:4] == ["gh", "api", "--paginate", "--slurp"]:
                return subprocess.CompletedProcess(cmd, 0, json.dumps([state["releases"]]), "")
            if cmd[:3] == ["gh", "release", "create"]:
                self.assertEqual(cmd[3], "v0.8.1-rc.1")
                self.assertIn("--verify-tag", cmd)
                self.assertIn("--draft", cmd)
                self.assertIn("--prerelease", cmd)
                state["releases"].append(
                    {
                        "id": 901,
                        "tag_name": "v0.8.1-rc.1",
                        "target_commitish": revision,
                        "draft": True,
                        "prerelease": True,
                        "name": metadata["title"],
                        "body": notes_body,
                        "assets": [],
                    }
                )
                return subprocess.CompletedProcess(cmd, 0, "https://github.com/weihyo/ropy/releases/tag/v0.8.1-rc.1\n", "")
            if cmd[:4] == ["gh", "api", "--method", "POST"] and "uploads.github.com" in cmd[4]:
                name = cmd[4].split("?name=", 1)[1]
                state["uploaded"].append(name)
                state["releases"][0]["assets"].append(make_remote_asset(name))
                return subprocess.CompletedProcess(cmd, 0, "{}", "")
            if cmd[:2] == ["gh", "api"] and cmd[2] == "repos/weihyo/ropy/releases/901":
                return subprocess.CompletedProcess(cmd, 0, json.dumps(state["releases"][0]), "")
            if cmd[:4] == ["gh", "api", "--method", "PATCH"] and cmd[4] == "repos/weihyo/ropy/releases/901":
                state["patched"].append(list(cmd))
                state["releases"][0]["draft"] = False
                return subprocess.CompletedProcess(cmd, 0, "{}", "")
            raise AssertionError(f"Unexpected command: {cmd}")

        release_id = self.mod.publish_release(
            self.config,
            assets_dir,
            meta_path,
            notes_path,
            repository="weihyo/ropy",
            tag="v0.8.1-rc.1",
            revision=revision,
            title=metadata["title"],
            prerelease=True,
            repo_root=repo,
            runner=fresh_runner,
        )
        self.assertEqual(release_id, 901)
        self.assertEqual(len(state["uploaded"]), 16)
        self.assertEqual(len(state["patched"]), 1)

        # 2. Resume after interrupted upload only uploads missing files and never re-creates draft.
        all_names = sorted(metadata["assets"].keys())
        already_uploaded = all_names[:10]
        resume_state = {
            "draft": {
                "id": 902,
                "tag_name": "v0.8.1-rc.1",
                "target_commitish": revision,
                "draft": True,
                "prerelease": True,
                "name": metadata["title"],
                "body": notes_body,
                "assets": [make_remote_asset(n) for n in already_uploaded],
            },
            "uploaded": [],
            "patched": False,
        }

        def resume_runner(cmd):
            if cmd[:4] == ["gh", "api", "--paginate", "--slurp"]:
                return subprocess.CompletedProcess(cmd, 0, json.dumps([[resume_state["draft"]]]), "")
            if cmd[:3] == ["gh", "release", "create"]:
                raise AssertionError("Resume must not create a second draft")
            if cmd[:4] == ["gh", "api", "--method", "POST"] and "uploads.github.com" in cmd[4]:
                name = cmd[4].split("?name=", 1)[1]
                resume_state["uploaded"].append(name)
                resume_state["draft"]["assets"].append(make_remote_asset(name))
                return subprocess.CompletedProcess(cmd, 0, "{}", "")
            if cmd[:2] == ["gh", "api"] and cmd[2] == "repos/weihyo/ropy/releases/902":
                return subprocess.CompletedProcess(cmd, 0, json.dumps(resume_state["draft"]), "")
            if cmd[:4] == ["gh", "api", "--method", "PATCH"] and cmd[4] == "repos/weihyo/ropy/releases/902":
                resume_state["patched"] = True
                return subprocess.CompletedProcess(cmd, 0, "{}", "")
            raise AssertionError(f"Unexpected command: {cmd}")

        resumed_id = self.mod.publish_release(
            self.config,
            assets_dir,
            meta_path,
            notes_path,
            repository="weihyo/ropy",
            tag="v0.8.1-rc.1",
            revision=revision,
            title=metadata["title"],
            prerelease=True,
            repo_root=repo,
            runner=resume_runner,
        )
        self.assertEqual(resumed_id, 902)
        self.assertEqual(resume_state["uploaded"], all_names[10:])
        self.assertTrue(resume_state["patched"])

        # 3. Fail-closed refusal cases must never upload or publish.
        base_draft = {
            "id": 903,
            "tag_name": "v0.8.1-rc.1",
            "target_commitish": revision,
            "draft": True,
            "prerelease": True,
            "name": metadata["title"],
            "body": notes_body,
            "assets": [],
        }
        refusal_cases = [
            ("already published", [{**base_draft, "draft": False}], "Published release already exists"),
            ("duplicate drafts", [base_draft, {**base_draft, "id": 904}], "Multiple draft releases"),
            ("commit mismatch", [{**base_draft, "target_commitish": "0" * 40}], "target_commitish"),
            ("prerelease mismatch", [{**base_draft, "prerelease": False}], "prerelease"),
            (
                "digest mismatch",
                [{**base_draft, "assets": [make_remote_asset(all_names[0], digest_override="sha256:" + "0" * 64)]}],
                "digest mismatch",
            ),
            (
                "partial state",
                [{**base_draft, "assets": [make_remote_asset(all_names[0], state="starter")]}],
                "not cleanly uploaded",
            ),
            (
                "unexpected extra asset",
                [{**base_draft, "assets": [{"name": "dist-manifest.json", "state": "uploaded", "size": 10, "digest": "sha256:" + "a" * 64}]}],
                "Unexpected remote asset",
            ),
        ]
        for label, remote_releases, expected_error in refusal_cases:
            with self.subTest(case=label):
                def refusal_runner(cmd, payload=remote_releases):
                    if cmd[:4] == ["gh", "api", "--paginate", "--slurp"]:
                        return subprocess.CompletedProcess(cmd, 0, json.dumps([payload]), "")
                    raise AssertionError(f"Refusal case {label!r} attempted mutation: {cmd}")

                with self.assertRaisesRegex(ValueError, expected_error):
                    self.mod.publish_release(
                        self.config,
                        assets_dir,
                        meta_path,
                        notes_path,
                        repository="weihyo/ropy",
                        tag="v0.8.1-rc.1",
                        revision=revision,
                        title=metadata["title"],
                        prerelease=True,
                        repo_root=repo,
                        runner=refusal_runner,
                    )

    def test_publish_retries_delayed_draft_visibility_and_fails_closed(self):
        repo, revision, assets_dir, meta_path, notes_path, metadata = self._prepare_assembled_for_publish()
        notes_body = notes_path.read_text(encoding="utf-8")

        def make_remote_asset(name: str):
            info = metadata["assets"][name]
            return {
                "name": name,
                "state": "uploaded",
                "size": info["size"],
                "digest": f"sha256:{info['sha256']}",
            }

        def make_draft(release_id: int, *, draft: bool = True):
            return {
                "id": release_id,
                "tag_name": "v0.8.1-rc.1",
                "target_commitish": revision,
                "draft": draft,
                "prerelease": True,
                "name": metadata["title"],
                "body": notes_body,
                "assets": [],
            }

        # 1. Eventual consistency lag after draft creation recovers without re-creating draft.
        created_draft = make_draft(910)
        state = {"creates": 0, "post_create_polls": 0, "uploaded": [], "patched": False}
        sleeps: list[float] = []

        def delayed_runner(cmd):
            if cmd[:4] == ["gh", "api", "--paginate", "--slurp"]:
                if state["creates"] == 0:
                    return subprocess.CompletedProcess(cmd, 0, json.dumps([[]]), "")
                state["post_create_polls"] += 1
                visible = [created_draft] if state["post_create_polls"] >= 3 else []
                return subprocess.CompletedProcess(cmd, 0, json.dumps([visible]), "")
            if cmd[:3] == ["gh", "release", "create"]:
                state["creates"] += 1
                return subprocess.CompletedProcess(cmd, 0, "https://github.com/weihyo/ropy/releases/tag/untagged-123\n", "")
            if cmd[:4] == ["gh", "api", "--method", "POST"] and "uploads.github.com" in cmd[4]:
                name = cmd[4].split("?name=", 1)[1]
                state["uploaded"].append(name)
                created_draft["assets"].append(make_remote_asset(name))
                return subprocess.CompletedProcess(cmd, 0, "{}", "")
            if cmd[:2] == ["gh", "api"] and cmd[2] == "repos/weihyo/ropy/releases/910":
                return subprocess.CompletedProcess(cmd, 0, json.dumps(created_draft), "")
            if cmd[:4] == ["gh", "api", "--method", "PATCH"] and cmd[4] == "repos/weihyo/ropy/releases/910":
                state["patched"] = True
                return subprocess.CompletedProcess(cmd, 0, "{}", "")
            raise AssertionError(f"Unexpected command: {cmd}")

        release_id = self.mod.publish_release(
            self.config,
            assets_dir,
            meta_path,
            notes_path,
            repository="weihyo/ropy",
            tag="v0.8.1-rc.1",
            revision=revision,
            title=metadata["title"],
            prerelease=True,
            repo_root=repo,
            runner=delayed_runner,
            draft_lookup_delays=(0.5, 1.0),
            sleep=sleeps.append,
        )
        self.assertEqual(release_id, 910)
        self.assertEqual(state["creates"], 1)
        self.assertEqual(state["post_create_polls"], 3)
        self.assertEqual(sleeps, [0.5, 1.0])
        self.assertEqual(len(state["uploaded"]), 16)
        self.assertTrue(state["patched"])

        # 2. Exhausted retries fail closed without re-creating, uploading or publishing.
        exhausted = {"creates": 0, "polls": 0}
        exhausted_sleeps: list[float] = []

        def missing_runner(cmd):
            if cmd[:4] == ["gh", "api", "--paginate", "--slurp"]:
                if exhausted["creates"] > 0:
                    exhausted["polls"] += 1
                return subprocess.CompletedProcess(cmd, 0, json.dumps([[]]), "")
            if cmd[:3] == ["gh", "release", "create"]:
                exhausted["creates"] += 1
                return subprocess.CompletedProcess(cmd, 0, "https://github.com/weihyo/ropy/releases/tag/untagged-456\n", "")
            raise AssertionError(f"Unexpected mutation after missing draft: {cmd}")

        with self.assertRaisesRegex(RuntimeError, "found 0 after 3 attempts"):
            self.mod.publish_release(
                self.config,
                assets_dir,
                meta_path,
                notes_path,
                repository="weihyo/ropy",
                tag="v0.8.1-rc.1",
                revision=revision,
                title=metadata["title"],
                prerelease=True,
                repo_root=repo,
                runner=missing_runner,
                draft_lookup_delays=(0.5, 1.0),
                sleep=exhausted_sleeps.append,
            )
        self.assertEqual(exhausted, {"creates": 1, "polls": 3})
        self.assertEqual(exhausted_sleeps, [0.5, 1.0])

        # 3. Conflicts during post-create lookup fail immediately without sleeping.
        conflict_cases = [
            ("published release", [make_draft(911, draft=False)], "Published release already exists"),
            ("duplicate drafts", [make_draft(912), make_draft(913)], "Multiple draft releases"),
        ]
        for label, post_create_payload, expected_error in conflict_cases:
            with self.subTest(case=label):
                conflict_state = {"creates": 0}
                conflict_sleeps: list[float] = []

                def conflict_runner(cmd, payload=post_create_payload, st=conflict_state):
                    if cmd[:4] == ["gh", "api", "--paginate", "--slurp"]:
                        result_payload = [] if st["creates"] == 0 else payload
                        return subprocess.CompletedProcess(cmd, 0, json.dumps([result_payload]), "")
                    if cmd[:3] == ["gh", "release", "create"]:
                        st["creates"] += 1
                        return subprocess.CompletedProcess(cmd, 0, "https://github.com/weihyo/ropy/releases/tag/untagged-789\n", "")
                    raise AssertionError(f"Conflict case {label!r} attempted mutation: {cmd}")

                with self.assertRaisesRegex(ValueError, expected_error):
                    self.mod.publish_release(
                        self.config,
                        assets_dir,
                        meta_path,
                        notes_path,
                        repository="weihyo/ropy",
                        tag="v0.8.1-rc.1",
                        revision=revision,
                        title=metadata["title"],
                        prerelease=True,
                        repo_root=repo,
                        runner=conflict_runner,
                        draft_lookup_delays=(0.5, 1.0),
                        sleep=conflict_sleeps.append,
                    )
                self.assertEqual(conflict_state["creates"], 1)
                self.assertEqual(conflict_sleeps, [])

    def test_linux_relr_package_rejects_ignored_linker_flag_or_missing_glibc_marker(self):
        repo = self.write_repo_fixture()
        binary = self.work / "ropy"
        output = self.work / "out"
        dynamic = " (RELR) 0x1000\n (RELRSZ) 8 (bytes)\n (RELRENT) 8 (bytes)\n"
        version = " Name: GLIBC_ABI_DT_RELR Flags: none Version: 4\n"

        for triple in ("aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"):
            target = self.config.target_by_triple(triple)
            self.assertIn("link-arg=-Wl,-z,pack-relative-relocs", target.rustflags)
            binary.write_bytes(synthetic_binary(triple))
            for readelf_output, expected_error in (
                (" (RELA) 0x1000\n", "missing DT_RELR"),
                (dynamic, "missing GLIBC_ABI_DT_RELR"),
            ):
                with (
                    self.subTest(triple=triple, expected_error=expected_error),
                    patch.object(self.mod, "git_rev_parse", return_value="a" * 40),
                    patch.object(self.mod.subprocess, "run", return_value=subprocess.CompletedProcess(
                        ["readelf"], 0, readelf_output, ""
                    )),
                ):
                    with self.assertRaisesRegex(ValueError, expected_error):
                        self.mod.package_target(
                            self.config, target.triple, output, repo_root=repo, prebuilt_binary=binary
                        )
                    self.assertFalse(output.exists())

            with patch.object(self.mod.subprocess, "run", return_value=subprocess.CompletedProcess(
                ["readelf"], 0, dynamic + version, ""
            )):
                self.mod.verify_packed_relative_relocations(binary, target)

        arm = self.config.target_by_triple("aarch64-unknown-linux-gnu")
        self.assertIn("link-arg=-fuse-ld=lld", arm.rustflags)
        matrix = self.config.build_matrix([arm.triple])
        self.assertIn("lld", matrix["include"][0]["apt_packages"].split())

    def test_windows_static_msvc_crt_config_env_and_pe_import_guard(self):
        win = self.config.target_by_triple("x86_64-pc-windows-msvc")
        self.assertTrue(win.requires_static_crt)
        self.assertEqual(win.rustflags, ("-C", "target-feature=+crt-static"))
        self.assertEqual(
            self.mod.target_rustflags_env_var(win.triple),
            "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS",
        )

        # Clean static-CRT PE passes; dynamic VCRUNTIME / UCRT imports fail closed.
        static_exe = self.work / "ropy-static.exe"
        static_exe.write_bytes(synthetic_pe_with_imports(["KERNEL32.dll", "user32.dll", "d3d11.dll"]))
        self.mod.verify_binary_architecture(static_exe, win.triple)
        self.mod.verify_static_msvc_crt(static_exe, win)

        dynamic_exe = self.work / "ropy-dynamic.exe"
        dynamic_exe.write_bytes(
            synthetic_pe_with_imports(["KERNEL32.dll", "VCRUNTIME140.dll", "api-ms-win-crt-runtime-l1-1-0.dll"])
        )
        self.mod.verify_binary_architecture(dynamic_exe, win.triple)
        with self.assertRaisesRegex(ValueError, "VCRUNTIME140.dll"):
            self.mod.verify_static_msvc_crt(dynamic_exe, win)

        # Verify build_release_binary forwards target rustflags via CARGO_TARGET_*_RUSTFLAGS.
        captured_env: dict[str, str] = {}
        fake_bin = self.work / "ropy.exe"
        fake_bin.write_bytes(b"ok")

        def fake_run(cmd, *, cwd, env, stdout, text, encoding, check):
            captured_env.update(env)
            artifact = json.dumps(
                {
                    "reason": "compiler-artifact",
                    "target": {"name": "ropy"},
                    "executable": str(fake_bin),
                }
            )
            return subprocess.CompletedProcess(cmd, 0, artifact + "\n", "")

        original_run = self.mod.subprocess.run
        self.mod.subprocess.run = fake_run
        try:
            built = self.mod.build_release_binary(
                win.triple, package_name="ropy", rustflags=win.rustflags, cwd=self.work
            )
        finally:
            self.mod.subprocess.run = original_run
        self.assertEqual(built, fake_bin)
        self.assertIn(
            "-C target-feature=+crt-static",
            captured_env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"],
        )

    def test_release_workflows_preserve_branch_protection_least_privilege_and_action_refs(self):
        release_yml = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn("\nname: Release\n", "\n" + release_yml)
        self.assertIn("cancel-in-progress: false", release_yml)
        # Only publish job may hold contents: write.
        self.assertEqual(release_yml.count("contents: write"), 1)
        self.assertIn("github.event_name == 'push' && github.ref_type == 'tag'", release_yml)
        self.assertIn("github.event_name == 'pull_request' && needs.plan.outputs.rehearsal", release_yml)
        for job in ("reverify-ci", "publish"):
            block = release_yml.split(f"  {job}:\n", 1)[1].split("    permissions:", 1)[0]
            self.assertIn("if: *publishing", block)
        self.assertIn("artifact-ids: ${{ needs.build.outputs.artifact-id }}", release_yml)
        self.assertIn('--manifest-sha256 "$MANIFEST_SHA256"', release_yml)
        # `jobs.plan` must not override check context name so branch protection keeps matching `plan`.
        plan_block = release_yml.split("  plan:\n", 1)[1].split("  verify-ci:\n", 1)[0]
        self.assertNotRegex(plan_block, r"(?m)^ {4}name[ \t]*:", "jobs.plan must keep literal check context `plan`")

        uses_re = re.compile(r"^\s*-?\s*uses:\s*(\S+)", re.MULTILINE)
        official_major = re.compile(
            r"(?:(?i:actions)/[^@]+|weihyo/(?:workflows|homebrew-tap)/\.github/workflows/[^/@]+\.yml)@v[0-9]+"
        )
        sha_pin_re = re.compile(r"^[^/]+/[^@]+@[0-9a-fA-F]{40}$")
        for workflow_name in (
            "release.yml",
            "build-release-artifacts.yml",
            "desktop-test.yml",
        ):
            text = (ROOT / ".github/workflows" / workflow_name).read_text(encoding="utf-8")
            for match in uses_re.finditer(text):
                ref = match.group(1)
                if ref.startswith("./") or official_major.fullmatch(ref):
                    continue
                self.assertRegex(
                    ref,
                    sha_pin_re,
                    f"{workflow_name}: {ref!r} requires a full commit SHA or an allowed major tag",
                )


if __name__ == "__main__":
    unittest.main()
