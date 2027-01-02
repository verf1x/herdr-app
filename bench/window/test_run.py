import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import run


class Desktop(unittest.TestCase):
    def test_seeded_profiles_explicitly_choose_both_appearances(self):
        with tempfile.TemporaryDirectory() as where:
            for appearance, palette in [("light", "paper"), ("dark", "graphite")]:
                profile = Path(where) / appearance
                profile.mkdir()
                run.write_appearance(profile, appearance)
                self.assertEqual(
                    json.loads((profile / "settings.json").read_text()),
                    {"appearance": appearance, "theme": palette},
                )

    def test_pixels_prove_the_requested_theme_and_reject_the_opposite(self):
        for appearance, color in [("light", bytes.fromhex("ffffff")),
                                  ("dark", bytes.fromhex("101114"))]:
            foreign = "dark" if appearance == "light" else "light"
            sampled = color * 6 + b"\xe0\x80\x20" * 4
            self.assertEqual(run.check_appearance(appearance, sampled), "#" + color.hex())
            with self.assertRaises(RuntimeError):
                run.check_appearance(foreign, sampled)
        with self.assertRaises(RuntimeError):
            run.check_appearance("dark", b"\0" * 30)

    def test_launch_targets_the_integrated_kit_window(self):
        self.assertEqual(run.desktop_command(), [run.BIN / "herdr-app", "--native"])
        with patch.object(run.sp, "run", return_value=subprocess.CompletedProcess([], 0, "47\n")) as search:
            self.assertEqual(run.desktop_window(), "47")
        self.assertIn("^Herdr Desktop$", search.call_args.args[0])

    def test_a_display_must_belong_to_a_private_xvfb(self):
        with tempfile.TemporaryDirectory() as where:
            root = Path(where)
            tmp = root / "tmp"
            proc = root / "proc"
            tmp.mkdir()
            (tmp / ".X11-unix").mkdir()
            (tmp / ".X42-lock").write_text("123\n")
            (proc / "123").mkdir(parents=True)
            cmdline = proc / "123/cmdline"
            cmdline.write_bytes(b"/usr/bin/Xvfb\0:42\0-nolisten\0tcp\0")
            self.assertTrue(run.private_display(":42", tmp, proc))
            self.assertFalse(run.private_display("host:42", tmp, proc))
            self.assertFalse(run.private_display(":43", tmp, proc))
            cmdline.write_bytes(b"/usr/bin/Xorg\0:42\0-nolisten\0tcp\0")
            self.assertFalse(run.private_display(":42", tmp, proc))
