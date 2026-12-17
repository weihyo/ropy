"""Regression tests for X11 window drag and popup focus helper scripts."""

import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
DRAG_SCRIPT = ROOT / "scripts" / "test_window_drag.py"
FOCUS_SCRIPT = ROOT / "scripts" / "test_popup_focus.py"

SPEC = importlib.util.spec_from_file_location("test_window_drag", DRAG_SCRIPT)
window_drag = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(window_drag)


class X11HelperTests(unittest.TestCase):
    def test_find_visible_windows_returns_empty_on_no_match_and_raises_on_errors(self):
        no_match = subprocess.CompletedProcess(
            ["xdotool"], returncode=1, stdout="", stderr=""
        )
        with patch.object(window_drag.subprocess, "run", return_value=no_match):
            self.assertEqual(window_drag.find_visible_windows(), [])

        display_error = subprocess.CompletedProcess(
            ["xdotool"], returncode=1, stdout="", stderr="Error: Can't open display\n"
        )
        with patch.object(window_drag.subprocess, "run", return_value=display_error):
            with self.assertRaises(subprocess.CalledProcessError):
                window_drag.find_visible_windows()

        found = subprocess.CompletedProcess(
            ["xdotool"], returncode=0, stdout="101\n202\n", stderr=""
        )
        with patch.object(window_drag.subprocess, "run", return_value=found):
            self.assertEqual(window_drag.find_visible_windows(), ["101", "202"])

    def test_geometry_parses_fields_and_raises_runtime_error_when_missing(self):
        complete = (
            "  Absolute upper-left X:  -120\n"
            "  Absolute upper-left Y:  45\n"
            "  Width: 400\n"
            "  Height: 550\n"
        )
        with patch.object(window_drag.subprocess, "check_output", return_value=complete):
            self.assertEqual(
                window_drag.geometry("12345"),
                {"X": -120, "Y": 45, "WIDTH": 400, "HEIGHT": 550},
            )

        incomplete = (
            "  Absolute upper-left X:  10\n"
            "  Absolute upper-left Y:  20\n"
            "  Height: 550\n"
        )
        with patch.object(window_drag.subprocess, "check_output", return_value=incomplete):
            with self.assertRaisesRegex(RuntimeError, "Width"):
                window_drag.geometry("12345")

    def test_popup_focus_help_succeeds_as_module_and_script(self):
        for command in (
            [sys.executable, "-m", "scripts.test_popup_focus", "--help"],
            [sys.executable, str(FOCUS_SCRIPT), "--help"],
        ):
            with self.subTest(command=command):
                result = subprocess.run(
                    command, cwd=ROOT, capture_output=True, text=True, check=False
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("--output", result.stdout)
                self.assertIn("--hotkey", result.stdout)


if __name__ == "__main__":
    unittest.main()
