"""Verify Hyprland popup fixture XDG isolation and process cleanup without Hyprland."""

import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock


SCRIPT = Path(__file__).with_name("hyprland_popup_fixture.py")
SPEC = importlib.util.spec_from_file_location("hyprland_popup_fixture", SCRIPT)
fixture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixture)


class HyprlandPopupFixtureTests(unittest.TestCase):
    def test_isolated_env_creates_private_xdg_dirs_when_unset(self):
        with tempfile.TemporaryDirectory() as directory:
            temp = Path(directory)
            env = fixture.isolated_env(temp, base_env={"WAYLAND_DISPLAY": "wayland-1"})
            self.assertEqual(env["XDG_CONFIG_HOME"], str((temp / "config").resolve()))
            self.assertEqual(env["XDG_DATA_HOME"], str((temp / "data").resolve()))
            self.assertTrue(Path(env["XDG_CONFIG_HOME"]).is_dir())
            self.assertTrue(Path(env["XDG_DATA_HOME"]).is_dir())

    def test_isolated_env_preserves_explicit_private_xdg_dirs_and_rejects_host_defaults(self):
        with tempfile.TemporaryDirectory() as directory:
            temp = Path(directory)
            private_cfg = temp / "custom-config"
            private_data = temp / "custom-data"
            env = fixture.isolated_env(
                temp,
                base_env={
                    "XDG_CONFIG_HOME": str(private_cfg),
                    "XDG_DATA_HOME": str(private_data),
                },
            )
            self.assertEqual(env["XDG_CONFIG_HOME"], str(private_cfg.resolve()))
            self.assertEqual(env["XDG_DATA_HOME"], str(private_data.resolve()))

            with self.assertRaisesRegex(AssertionError, "DISPLAY"):
                fixture.isolated_env(temp, base_env={"DISPLAY": ":0"})
            with self.assertRaisesRegex(AssertionError, "XDG_CONFIG_HOME"):
                fixture.isolated_env(temp, base_env={"XDG_CONFIG_HOME": str(Path.home() / ".config")})
            with self.assertRaisesRegex(AssertionError, "XDG_DATA_HOME"):
                fixture.isolated_env(temp, base_env={"XDG_DATA_HOME": str(Path.home() / ".local/share")})

    def test_terminate_processes_continues_when_first_termination_fails(self):
        app = Mock()
        app.poll.return_value = None
        app.terminate.side_effect = OSError("app termination failed")
        peer = Mock()
        peer.poll.return_value = None

        errors = fixture.terminate_processes([app, peer])

        self.assertEqual(len(errors), 1)
        self.assertIn("app termination failed", str(errors[0]))
        peer.terminate.assert_called_once_with()
        peer.wait.assert_called_once_with(timeout=5)


if __name__ == "__main__":
    unittest.main()
