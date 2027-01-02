"""Guard checks only. No desktop, process creation or Win32 calls."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, call, patch

import windows_smoke as smoke


class Guards(unittest.TestCase):
    def test_engine_can_become_ready_after_the_window(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "engine.log").write_text("")
            def start(_):
                (root / "journal.db").write_bytes(b"journal")
                (root / "run").mkdir()
                (root / "run/engine").touch()
            check = Mock()
            with patch.object(smoke.time, "sleep", side_effect=start):
                smoke.wait_for_engine(root, root, check)
            self.assertGreaterEqual(check.call_count, 2)
            (root / "engine.log").write_text("Error: startup failed")
            with self.assertRaisesRegex(RuntimeError, "Engine reported"):
                smoke.wait_for_engine(root, root, check)
            (root / "engine.log").write_text("")
            (root / "run/engine").unlink()
            with patch.object(smoke.time, "monotonic", side_effect=[0, 30]):
                with self.assertRaisesRegex(RuntimeError, "socket"):
                    smoke.wait_for_engine(root, root, check)

    def test_cleanup_retries_only_temporary_sharing_violations(self):
        busy = PermissionError("db still mapped")
        busy.winerror = 32
        denied = PermissionError("access denied")
        denied.winerror = 5
        with patch.object(smoke.time, "sleep"):
            directory = Mock()
            directory.cleanup.side_effect = [busy, None]
            smoke.cleanup_profile(directory)
            self.assertEqual(directory.cleanup.call_count, 2)
            directory = Mock()
            directory.cleanup.side_effect = denied
            with self.assertRaises(PermissionError):
                smoke.cleanup_profile(directory)
            directory.cleanup.assert_called_once()
            directory = Mock()
            directory.cleanup.side_effect = busy
            with self.assertRaises(PermissionError):
                smoke.cleanup_profile(directory)
            self.assertLessEqual(directory.cleanup.call_count, 12)

    def test_assignment_failure_terminates_only_the_suspended_child(self):
        kernel = Mock()
        kernel.AssignProcessToJobObject.return_value = 0
        with patch.object(smoke, "checked", side_effect=OSError("job refused")):
            with self.assertRaises(OSError):
                smoke.resume_owned(kernel, "job", "child", "thread")
        self.assertEqual(kernel.mock_calls, [
            call.AssignProcessToJobObject("job", "child"),
            call.TerminateProcess("child", 1),
        ])

    def test_assignment_must_precede_resume(self):
        kernel = Mock()
        kernel.ResumeThread.return_value = 1
        smoke.resume_owned(kernel, "job", "child", "thread")
        self.assertEqual(kernel.mock_calls, [
            call.AssignProcessToJobObject("job", "child"),
            call.ResumeThread("thread"),
        ])

    def test_stale_handle_and_dead_owner_are_rejected(self):
        first = (17, 1000, 600)
        smoke.verify_window(first, (17, 800, 600), True)
        for current, running in [(None, True), ((19, 800, 600), True), (first, False)]:
            with self.assertRaises(RuntimeError):
                smoke.verify_window(first, current, running)

    def test_profiles_and_session_are_fresh_without_inherited_credentials(self):
        parent = {
            "SystemRoot": "C:/Windows", "HOME": "private", "PATH": "private",
            "CODEX_HOME": "private", "HERDR_APP_HOME": "private",
            "HC_SESSION": "private", "API_TOKEN": "private",
        }
        sessions = set()
        for mode in ("kit", "classic", "kit-local", "classic-local"):
            with tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                local = root / "local"
                local.mkdir()
                env = smoke.environment(root, local, root / "core", mode, parent)
                self.assertNotIn("API_TOKEN", env)
                self.assertNotIn("private", ";".join(env.values()))
                self.assertEqual(env["HC_SESSION"], env["HERDR_CORE_SESSION"])
                self.assertNotIn(env["HC_SESSION"], sessions)
                sessions.add(env["HC_SESSION"])
                profile = local if mode.endswith("local") else root
                self.assertEqual(Path(env["HERDR_APP_HOME"]).parent, profile)
                self.assertEqual(Path(env["HERDR_NATIVE_HOME"]).parent, root)
                for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
                            "CODEX_HOME", "CLAUDE_CONFIG_DIR", "TEMP", "TMP"):
                    self.assertTrue(Path(env[key]).is_relative_to(root))


if __name__ == "__main__":
    unittest.main()
