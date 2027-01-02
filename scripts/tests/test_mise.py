"""Exercise individual development tasks without compiling or using a desktop."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


class MiseTaskTests(unittest.TestCase):
    def test_workspace_tasks_preserve_cargo_override_and_avoid_script_discovery(self):
        with tempfile.TemporaryDirectory() as directory:
            command = Path(directory) / "cargo"
            command.write_text('#!/bin/sh\nprintf "%s\\n" "$*"\n')
            command.chmod(0o755)
            # Narrow tasks must never recurse into Python test discovery.
            python = Path(directory) / "python3"
            python.write_text("#!/bin/sh\nexit 17\n")
            python.chmod(0o755)
            env = dict(os.environ, PATH=f"{directory}:{os.environ['PATH']}",
                       CARGO=f"{command} wrapped", RUNNER_OS="Windows")
            for task in ("check:workspace", "test:workspace", "lint", "doc", "fmt", "fmt:check"):
                with self.subTest(task=task):
                    result = subprocess.run(
                        ["mise", "run", "--no-global", "--force", task],
                        cwd=ROOT, env=env, capture_output=True, text=True,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)
                    arguments = result.stdout.splitlines()[-1].split()
                    self.assertEqual(arguments[0], "wrapped")
                    self.assertIn("--all" if task.startswith("fmt") else "--workspace", arguments)
                    if task == "test:workspace":
                        self.assertEqual(result.stdout.strip(), "wrapped test --locked --workspace --all-features")


if __name__ == "__main__":
    unittest.main()
