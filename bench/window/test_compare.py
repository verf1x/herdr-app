import contextlib
import io
import json
from pathlib import Path
import runpy
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[2] / "scripts/test-native-window"
benchmark = runpy.run_path(str(SCRIPT))


class Comparison(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.before = self.root / "shop/light.json"
        self.before.parent.mkdir()
        self.after = self.root / "light.json"
        self.base = dict(screen="1440x900", sample={"sessions": 1000}, clips={})
        self.before.write_text(json.dumps(self.base))

    def test_different_clips_or_speed_workloads_cannot_be_compared(self):
        for left, right in [
            (self.base, dict(self.base, clips={"scroll": {}})),
            (self.base, dict(self.base, samples={"rest": {}})),
            (dict(self.base, samples={"rest": {}}), dict(self.base, samples={"typing": {}})),
        ]:
            for a, b in [(left, right), (right, left)]:
                with self.subTest(a=a, b=b):
                    self.before.write_text(json.dumps(a))
                    self.after.write_text(json.dumps(b))
                    with self.assertRaisesRegex(ValueError, "incompatible workloads"):
                        benchmark["compare"](self.before, self.after)

    def invoke(self, *args, local=True, languages="eng", image=None):
        def execute(command, **kwargs):
            self.commands.append(command)
            if command[:3] == ["docker", "image", "inspect"]:
                return SimpleNamespace(returncode=0 if local else 1)
            if "--list-langs" in command:
                return SimpleNamespace(returncode=0 if languages else 127, stdout=languages)
            return SimpleNamespace(returncode=0)

        self.commands = []
        env = {} if image is None else {"HERDR_WINDOW_IMAGE": image}
        main = benchmark["main"]
        with patch.dict(main.__globals__, RESULTS=self.root), \
                patch.object(sys, "argv", [str(SCRIPT), "--theme", "light", "--name", "site",
                                           "--bin", str(self.root), "--compare", "shop", *args]), \
                patch.dict("os.environ", env, clear=True), patch("os.getuid", return_value=1000, create=True), \
                patch("os.getgid", return_value=1000, create=True), patch("subprocess.run", side_effect=execute) as run, \
                contextlib.redirect_stderr(io.StringIO()) as err, \
                contextlib.redirect_stdout(io.StringIO()), self.assertRaises(SystemExit) as exit:
            main()
        return exit.exception.code, err.getvalue(), run.call_args.args[0]

    def test_speed_mismatch_is_rejected_before_docker(self):
        for args, samples in [(("--speed",), {}), ((), {"samples": {"rest": {}}})]:
            with self.subTest(args=args):
                self.before.write_text(json.dumps(dict(self.base, **samples)))
                code, error, _ = self.invoke(*args)
                self.assertEqual(code, 2)
                self.assertIn("incompatible --speed", error)

    def binaries(self):
        (self.root / "examples").mkdir()
        for binary in ("herdr-app", "herdr-native-engine", "examples/seed", "examples/stand-in"):
            (self.root / binary).touch()

    def test_stale_or_incomplete_ocr_image_fails_before_creating_results(self):
        self.binaries()
        self.before.write_text(json.dumps(dict(self.base, samples={})))
        for languages in ("", "osd\n"):
            with self.subTest(languages=languages):
                code, error, probe = self.invoke("--speed", languages=languages)
                self.assertEqual(code, 2)
                self.assertIn("tesseract", error)
                self.assertIn("docker build -t herdr-app-window:local bench/window", error)
                self.assertIn("--list-langs", probe)
                self.assertIn("--pull=never", probe)
                self.assertIn("--network=none", probe)
                self.assertFalse((self.root / "site").exists())

    def test_only_a_missing_default_image_is_built(self):
        self.binaries()
        code, error, _ = self.invoke(local=False, image="local:mine")
        self.assertEqual(code, 2)
        self.assertIn("must be a local image", error)
        self.assertFalse(any(c[:2] == ["docker", "build"] for c in self.commands))
        code, error, _ = self.invoke(local=False)
        self.assertEqual(code, 0, error)
        self.assertTrue(any(c[:2] == ["docker", "build"] for c in self.commands))

    def test_custom_image_is_checked_and_used_without_replacement(self):
        self.binaries()
        self.before.write_text(json.dumps(dict(self.base, samples={})))
        code, error, _ = self.invoke("--speed", image="local:mine", languages="")
        self.assertEqual(code, 2)
        self.assertIn("HERDR_WINDOW_IMAGE", error)
        self.assertNotIn("docker build", error)
        self.assertFalse(any(c[:2] == ["docker", "build"] for c in self.commands))
        code, error, command = self.invoke("--speed", image="local:mine", languages="eng\nosd\n")
        self.assertEqual(code, 0, error)
        self.assertIn("local:mine", command)
        self.assertEqual(len([c for c in self.commands if "--list-langs" in c and "local:mine" in c]), 1)
        self.assertFalse(any(c[:2] == ["docker", "build"] for c in self.commands))

    def test_matching_run_gives_the_unprivileged_user_a_writable_tmp(self):
        self.binaries()
        code, error, command = self.invoke()
        self.assertFalse(any("--list-langs" in c for c in self.commands))
        self.assertEqual(code, 0, error)
        self.assertEqual(command[command.index("--tmpfs") + 1], "/tmp:exec,size=1024m,mode=1777")

    def test_matching_speed_reports_print_each_workload(self):
        for path, avg in [(self.before, 12), (self.after, 8)]:
            sample = dict(parts={"window": {"avg_ms": avg}}, stall_ms=1)
            path.write_text(json.dumps(dict(self.base, samples={"typing": sample, "rest": sample})))
        with contextlib.redirect_stdout(io.StringIO()) as output:
            benchmark["compare"](self.before, self.after)
        for workload in ("typing", "rest"):
            self.assertIn(f"light/{workload} avg_ms: 12.00 -> 8.00", output.getvalue())
