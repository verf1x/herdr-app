import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock
import window_theme as theme


class Messages(unittest.TestCase):
    def test_only_the_owned_window_gets_a_click(self):
        send = Mock()
        theme.click(lambda: (73, 900, 600), send, 50, 80)
        self.assertEqual([call.args[:3] for call in send.call_args_list],
                         [(73, 512, 0), (73, 513, 1), (73, 514, 0)])

    def test_recheck_before_each_message(self):
        send = Mock()
        owned = Mock(side_effect=[(73, 900, 600), RuntimeError("gone")])
        with self.assertRaises(RuntimeError):
            theme.click(owned, send, 50, 80)
        self.assertEqual(send.call_count, 1)

    def test_outside_client_area_never_gets_a_message(self):
        send = Mock()
        for x, y in ((-1, 0), (900, 0), (0, 600)):
            with self.assertRaises(RuntimeError):
                theme.click(lambda: (73, 900, 600), send, x, y)
        send.assert_not_called()

    def test_inactive_theme_does_not_count_as_selected(self):
        settings = {"appearance": "light", "theme": {"light": "paper", "dark": "stillglass"}}
        theme.verify_theme(settings, "light", "paper")
        with self.assertRaises(RuntimeError):
            theme.verify_theme(settings, "dark", "stillglass")
        with self.assertRaises(RuntimeError):
            theme.verify_theme(settings, "light", "win98")


class Package(unittest.TestCase):
    def test_only_complete_unpacked_candidates_are_accepted(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name in theme.smoke.PACKAGE_FILES:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"fixture")
            exe = root / "bin/window.exe"
            manifest = root / "build.json"
            with self.assertRaises(RuntimeError):
                theme.package(root / "bin/herdr-desktop.exe")
            with self.assertRaises(RuntimeError):
                theme.package(exe)
            manifest.write_text(json.dumps(dict(format=2, repo="verf1x/herdr-app", tag="v0.1.21",
                                                target="herdr-desktop-windows-x64.zip", wire=58)))
            self.assertEqual(theme.package(exe), (exe, root / "core"))
            (root / "core/herdr-core.exe").unlink()
            with self.assertRaises(RuntimeError):
                theme.package(exe)

    def test_screenshot_requires_a_png_header_at_the_expected_scale(self):
        for data in (b"", b"not a screenshot", b"\x89PNG\r\n\x1a\n" + bytes(32)):
            with self.assertRaises(RuntimeError):
                theme.check_frame(data)
