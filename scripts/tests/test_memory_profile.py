"""Exercise profiling without macOS tools or a running application."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "memory_profile.sh"


class MemoryProfileTests(unittest.TestCase):
    def run_profile(self, failure="", *, args=(), pgrep_output="123", missing_tool=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        tools = root / "bin"
        tools.mkdir()
        pgrep_body = (
            "\n".join(f"echo {line}" for line in pgrep_output.splitlines())
            if pgrep_output
            else "exit 1"
        )
        fixtures = {
            "pgrep": pgrep_body,
            "ps": "echo process",
            "vmmap": '''if [ "$FAIL_TOOL" = "vmmap:$1" ]; then
echo "vmmap failed" >&2; exit 23
fi
echo memory''',
            "heap": '''if [ "$FAIL_TOOL" = "heap:$1" ]; then
echo "heap failed" >&2; exit 23
fi
i=0
while [ "$i" -lt 2000 ]; do echo "allocation $i"; i=$((i + 1)); done''',
        }
        for name, body in fixtures.items():
            if name == missing_tool:
                continue
            executable = tools / name
            executable.write_text("#!/bin/bash\n" + body + "\n")
            executable.chmod(0o755)
        if missing_tool:
            (tools / "bash").symlink_to(shutil.which("bash"))
        path_env = str(tools) if missing_tool else f"{tools}:{os.environ['PATH']}"
        result = subprocess.run(
            ["bash", str(SCRIPT), *args], cwd=root,
            env={**os.environ, "PATH": path_env, "FAIL_TOOL": failure},
            capture_output=True, text=True, check=False,
        )
        target = root / "target"
        reports = list(target.glob("memory_profile_*")) if target.exists() else []
        return result, reports

    def test_tool_failures_are_reported_without_success_message(self):
        for failure in ("vmmap:--summary", "vmmap:123", "heap:123", "heap:--addresses=all"):
            with self.subTest(failure=failure):
                result, reports = self.run_profile(failure)
                self.assertEqual(len(reports), 1)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("failed", result.stderr)
                self.assertNotIn("=== Full reports saved", result.stdout)

    def test_large_heap_output_is_saved_and_summarized(self):
        result, reports = self.run_profile()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(reports), 1)
        report = reports[0]
        self.assertIn("=== Full reports saved", result.stdout)
        full = (report / "heap.txt").read_text().splitlines()
        self.assertEqual(len(full), 2000)
        self.assertEqual((report / "heap_summary.txt").read_text().splitlines(), full[:50])
        self.assertEqual((report / "heap_addresses.txt").read_text().splitlines(), full[-20:])

    def test_multiple_pids_from_pgrep_fail_before_creating_output_dir(self):
        result, reports = self.run_profile(pgrep_output="123\n456")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("multiple ropy processes", result.stderr)
        self.assertEqual(reports, [])

    def test_invalid_pid_argument_exits_2_before_creating_output_dir(self):
        result, reports = self.run_profile(args=("not-a-pid",))
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("invalid PID", result.stderr)
        self.assertEqual(reports, [])

    def test_missing_profiling_tool_fails_before_creating_output_dir(self):
        for tool in ("vmmap", "heap"):
            with self.subTest(tool=tool):
                result, reports = self.run_profile(args=("123",), missing_tool=tool)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"'{tool}' not found", result.stderr)
                self.assertEqual(reports, [])
