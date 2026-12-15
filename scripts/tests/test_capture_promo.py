"""Check the offscreen capture CLI without requiring a GPU or desktop."""

from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "capture_promo", Path(__file__).resolve().parents[1] / "capture_promo.py"
)
promo = importlib.util.module_from_spec(spec)
spec.loader.exec_module(promo)


class CapturePromoTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.output = self.root / "output"
        self.binary = self.root / "custom target/debug/ropy"
        self.binary.parent.mkdir(parents=True)
        self.binary.touch()

    def capture(self, *args):
        argv = ["capture_promo.py", "--output", str(self.output), *args]
        with patch.object(promo, "ROOT", self.root), \
             patch.object(promo.platform, "system", return_value="Darwin"), \
             patch.object(sys, "argv", argv), redirect_stdout(io.StringIO()) as output:
            promo.main()
        return Path(output.getvalue().strip())

    def test_capture_default_and_explicit_binary_publish_only_the_hero(self):
        builds = []

        def run(args, **kwargs):
            if args[0] == "cargo":
                builds.append(args)
                self.assertEqual(args[args.index("--features") + 1], "driver")
                artifact = {"reason": "compiler-artifact", "target": {"name": "ropy", "kind": ["bin"]},
                            "executable": str(self.binary)}
                return subprocess.CompletedProcess(args, 0, stdout=json.dumps(artifact))

            self.assertEqual(Path(args[0]), self.binary)
            self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
            if args[1] == "--compose-promo":
                self.assertEqual(args[2], "--hero")
                hero, light, grid = map(Path, args[3:])
                hero.write_text(f"{light.read_text()},{grid.read_text()}")
            else:
                self.assertEqual(args[1:3], ["--promo", "--screenshot"])
                self.assertIn(args[3:-2], (["ropy-light"], ["--grid", "ropy-dark"]))
                Path(args[-1]).write_text(" ".join(args[3:-1]))
            return subprocess.CompletedProcess(args, 0)

        with patch.dict(os.environ, clear=True), patch.object(promo.subprocess, "run", side_effect=run):
            hero = self.capture()
            self.assertEqual(hero, self.output / "ropy-hero.png")
            self.assertEqual(hero.read_text(), "ropy-light en,--grid ropy-dark en")
            self.assertEqual(list(self.output.iterdir()), [hero])
            self.assertEqual(len(builds), 1)

            explicit = self.capture("--language", "zh-CN", "--binary", str(self.binary))
            self.assertEqual(len(builds), 1)
            self.assertEqual(explicit, hero)
            self.assertEqual(hero.read_text(), "ropy-light zh-CN,--grid ropy-dark zh-CN")
            self.assertEqual(list(self.output.iterdir()), [hero])

    def test_capture_build_failure_or_missing_artifact_never_uses_stale_binary(self):
        stale = self.root / "target/debug/ropy"
        stale.parent.mkdir(parents=True)
        stale.touch()
        for status in (0, 7):
            result = subprocess.CompletedProcess(["cargo"], status, stdout="")
            with self.subTest(status=status), patch.dict(os.environ, clear=True), \
                 patch.object(promo.subprocess, "run", return_value=result) as run:
                with self.assertRaises((RuntimeError, subprocess.CalledProcessError)):
                    self.capture()
                run.assert_called_once()
                self.assertEqual(run.call_args.args[0][0], "cargo")

    def test_capture_inherited_transport_rejected_before_launch(self):
        with patch.dict(os.environ, GPUI_KIT_DRIVER="stdin"), redirect_stderr(io.StringIO()), \
             patch.object(promo.subprocess, "run") as run:
            with self.assertRaises(SystemExit):
                self.capture("--binary", str(self.binary))
            run.assert_not_called()

    def test_capture_failed_render_or_composition_keeps_previous_hero_and_log(self):
        for stage, failure in [
            ("--promo", subprocess.TimeoutExpired("ropy", 30)),
            ("--compose-promo", subprocess.CalledProcessError(1, "ropy")),
        ]:
            self.output = self.root / stage
            self.output.mkdir()
            hero = self.output / "ropy-hero.png"
            hero.write_bytes(b"previous")

            def fail(args, **kwargs):
                self.assertTrue(kwargs["check"])
                self.assertGreater(kwargs["timeout"], 0)
                target = Path(args[3] if args[1] == "--compose-promo" else args[-1])
                target.write_bytes(b"partial")
                if args[1] == stage:
                    (target.parent / "profile").mkdir()
                    raise failure
                return subprocess.CompletedProcess(args, 0)

            with self.subTest(stage=stage), patch.dict(os.environ, clear=True), \
                 patch.object(promo.subprocess, "run", side_effect=fail):
                with self.assertRaises(RuntimeError) as error:
                    self.capture("--binary", str(self.binary))
                log, = self.output.glob("*.log")
                self.assertIn(str(log), str(error.exception))
                self.assertIn(str(failure), log.read_text())
                self.assertEqual(hero.read_bytes(), b"previous")
                self.assertEqual(set(self.output.iterdir()), {hero, log})
