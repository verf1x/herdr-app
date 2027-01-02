import contextlib
import io
import json
from pathlib import Path
import runpy
import sys
import tempfile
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

    def invoke(self, *args):
        main = benchmark["main"]
        with patch.dict(main.__globals__, RESULTS=self.root), \
                patch.object(sys, "argv", [str(SCRIPT), "--theme", "light", "--name", "site",
                                           "--bin", str(self.root), "--compare", "shop", *args]), \
                patch("subprocess.run") as run, contextlib.redirect_stderr(io.StringIO()) as err, \
                contextlib.redirect_stdout(io.StringIO()), self.assertRaises(SystemExit) as exit:
            run.return_value.returncode = 0
            main()
        return exit.exception.code, err.getvalue(), run.call_args.args[0]

    def test_speed_mismatch_is_rejected_before_docker(self):
        for args, samples in [(("--speed",), {}), ((), {"samples": {"rest": {}}})]:
            with self.subTest(args=args):
                self.before.write_text(json.dumps(dict(self.base, **samples)))
                code, error, _ = self.invoke(*args)
                self.assertEqual(code, 2)
                self.assertIn("incompatible --speed", error)

    def test_matching_run_gives_the_unprivileged_user_a_writable_tmp(self):
        (self.root / "examples").mkdir()
        for binary in ("herdr-app", "herdr-native-engine", "examples/seed", "examples/stand-in"):
            (self.root / binary).touch()
        with patch("os.getuid", return_value=1000, create=True), patch("os.getgid", return_value=1000, create=True):
            code, error, command = self.invoke()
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
