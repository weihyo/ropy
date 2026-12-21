"""Exercise the local gate and the desktop CI stages without a real desktop."""

import os
import shutil
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
FORMAT_COMMAND = "cargo fmt --all --check"
WORKSPACE_TEST = "cargo test --locked --workspace --all-features"
TRAY_TEST = "dbus-run-session -- cargo test --locked -p ropy test_tray_without_gtk_initializes_refreshes_and_drops -- --ignored"
CROSS_BUILD = "cargo build --locked --workspace --all-targets --all-features"
CLIPPY_COMMANDS = [
    "cargo clippy --locked --workspace --all-targets -- -D warnings",
    "cargo clippy --locked --workspace --all-targets --all-features -- -D warnings",
]


class PrecheckTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)
        self.log = self.work / "commands"
        self.env = dict(
            os.environ,
            PATH=f"{self.work}:/usr/bin:/bin",
            CARGO="cargo",
            PRECHECK_TEST_LOG=str(self.log),
            PRECHECK_FAIL_COMMAND="",
        )
        self.env.pop("RUNNER_OS", None)
        for name in ("cargo", "python3", "shfmt", "dbus-run-session"):
            command = self.work / name
            command.write_text('''#!/bin/bash
set -eu
name="${0##*/}"
printf '%s %s\\n' "$name" "$*" >> "$PRECHECK_TEST_LOG"
if [[ "$name $*" == "$PRECHECK_FAIL_COMMAND" ]]; then
    exit 17
fi
''')
            command.chmod(0o755)

        (self.work / "uname").write_text('#!/bin/sh\necho "${PRECHECK_TEST_OS:-Linux}"\n')
        (self.work / "uname").chmod(0o755)

        # Never start the real clipboard benchmark, even if platform dispatch regresses.
        self.scripts = self.work / "scripts"
        bench = self.scripts / "bench/clipboard"
        bench.mkdir(parents=True)
        for name in ("precheck.sh", "ci.sh"):
            shutil.copy(ROOT / "scripts" / name, self.scripts / name)
        shutil.copy(self.work / "cargo", bench / "run.sh")

    def test_light_gate_blocks_missing_ci_script_before_default_cargo_fallback(self):
        (self.scripts / "ci.sh").unlink()
        result, commands = self.run_precheck("--check", "--light")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(commands, [])

    def test_ci_linux_runs_isolated_checks_and_both_ignored_tests(self):
        self.env["RUNNER_OS"] = "Linux"
        result, commands = self.run_script("ci.sh", "test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(commands, [
            "run.sh clipkit",
            WORKSPACE_TEST,
            TRAY_TEST,
            "cargo test --locked -p ropy --all-features test_write_image_submits_valid_cached_png_larger_than_read_budget -- --ignored",
        ])

    def test_ci_cross_platform_builds_all_targets_before_workspace_tests(self):
        for platform in ("macOS", "Windows"):
            with self.subTest(platform=platform):
                self.env["RUNNER_OS"] = platform
                result, commands = self.run_script("ci.sh", "test")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(commands, [CROSS_BUILD, WORKSPACE_TEST])

    def test_ci_platform_failure_stops_before_workspace_tests(self):
        for platform, failed in (("Linux", "run.sh clipkit"), ("Windows", CROSS_BUILD)):
            with self.subTest(platform=platform):
                self.env["RUNNER_OS"] = platform
                result, commands = self.run_script("ci.sh", "test", fail_command=failed)
                self.assertEqual(result.returncode, 17, result.stderr)
                self.assertEqual(commands, [failed])

    def test_precheck_linux_tray_failure_blocks_later_checks(self):
        result, commands = self.run_precheck("--check", "--rust", fail_command=TRAY_TEST)
        self.assertEqual(result.returncode, 17, result.stderr)
        self.assertIn(TRAY_TEST, commands)
        self.assertFalse(any("cargo doc" in command for command in commands))

    def test_precheck_other_platforms_do_not_require_dbus(self):
        for platform in ("Darwin", "MINGW64_NT"):
            with self.subTest(platform=platform):
                self.env["PRECHECK_TEST_OS"] = platform
                result, commands = self.run_precheck("--check", "--rust")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertFalse(any("dbus-run-session" in command for command in commands))

    def test_precheck_linux_missing_dbus_fails_explicitly(self):
        (self.work / "dbus-run-session").unlink()
        for name in ("bash", "dirname", "cat"):
            (self.work / name).symlink_to(shutil.which(name))
        self.env["PATH"] = str(self.work)
        result, _ = self.run_precheck("--check", "--rust")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires dbus-run-session", result.stderr)

    def run_precheck(self, *args, fail_command=""):
        return self.run_script("precheck.sh", *args, fail_command=fail_command)

    def run_script(self, name, *args, fail_command=""):
        self.log.unlink(missing_ok=True)
        self.env["PRECHECK_FAIL_COMMAND"] = fail_command
        result = subprocess.run(
            ["bash", str(self.scripts / name), *args],
            cwd=self.work, env=self.env, capture_output=True, text=True,
        )
        commands = self.log.read_text().splitlines() if self.log.exists() else []
        return result, commands

    def test_precheck_format_drift_stops_before_compilation(self):
        result, commands = self.run_precheck(
            "--check", fail_command=FORMAT_COMMAND
        )
        self.assertEqual(result.returncode, 17, result.stderr)
        self.assertEqual(commands, [FORMAT_COMMAND])

    def test_precheck_resource_failure_stops_before_compilation(self):
        result, commands = self.run_precheck(
            "--check", fail_command="python3 scripts/check/check_i18n.py"
        )
        self.assertEqual(result.returncode, 17, result.stderr)
        self.assertFalse(any("clippy" in c or "cargo test" in c for c in commands))

    def test_precheck_light_phase_avoids_compilation(self):
        result, commands = self.run_precheck("--check", "--light")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(FORMAT_COMMAND, commands)
        self.assertIn("python3 scripts/check/check_i18n.py", commands)
        self.assertIn("python3 scripts/check/check_themes.py", commands)
        self.assertIn("python3 -m unittest discover -s scripts/tests", commands)
        self.assertFalse(any(".agents/skills/" in c for c in commands))
        self.assertFalse(any("clippy" in c or "cargo test" in c for c in commands))
        self.assertFalse(any(c.startswith("shfmt -w") for c in commands))

    def test_precheck_local_mode_formats_scripts_directory_with_shfmt(self):
        result, commands = self.run_precheck("--light")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("cargo fmt --all", commands)
        self.assertIn("shfmt -w scripts", commands)
        self.assertFalse(any(c.startswith("shfmt") and c != "shfmt -w scripts" for c in commands))

    def test_precheck_script_failure_stops_before_compilation(self):
        result, commands = self.run_precheck(
            "--check", fail_command="python3 -m unittest discover -s scripts/tests"
        )
        self.assertEqual(result.returncode, 17, result.stderr)
        self.assertFalse(any("clippy" in command or "cargo test" in command for command in commands))

    def test_precheck_clippy_only_runs_both_feature_sets(self):
        result, commands = self.run_precheck("--check", "--clippy")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(commands, CLIPPY_COMMANDS)

    def test_precheck_either_clippy_failure_stops_before_tests(self):
        for failed in CLIPPY_COMMANDS:
            with self.subTest(failed=failed):
                result, commands = self.run_precheck("--check", "--rust", fail_command=failed)
                self.assertEqual(result.returncode, 17, result.stderr)
                self.assertEqual(commands[-1], failed)

    def test_precheck_split_phases_match_full_local_gate(self):
        result, full = self.run_precheck("--check")
        self.assertEqual(result.returncode, 0, result.stderr)
        result, light = self.run_precheck("--check", "--light")
        self.assertEqual(result.returncode, 0, result.stderr)
        result, rust = self.run_precheck("--check", "--rust")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(full, light + rust)
        self.assertEqual([c for c in rust if c.startswith("cargo clippy ")], CLIPPY_COMMANDS)
        self.assertEqual([c for c in rust if c.startswith("cargo test ")], [WORKSPACE_TEST])
        self.assertNotIn("run.sh clipkit", full)
        self.assertNotIn(CROSS_BUILD, full)
        self.assertIn("cargo doc --locked --workspace --no-deps", rust)
        self.assertFalse(any(c.startswith("cargo check") for c in full))

    def test_precheck_invalid_arguments_fail_before_running_checks(self):
        for args in (("--unknown",), ("--light", "--rust"), ("--rust", "--clippy")):
            with self.subTest(args=args):
                result, commands = self.run_precheck(*args)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(commands, [])


if __name__ == "__main__":
    unittest.main()
