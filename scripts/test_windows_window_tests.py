"""Runner logic only. No Win32 calls or test executables."""
from contextlib import nullcontext
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import windows_window_tests as runner


SUMMARY = "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.03s"
LOG = f"""running 3 tests
test shortcuts::the_two_columns_lead_to_all_active_keys_and_back ... ok
test workspace::no_project_starts_in_its_own_folder_and_can_be_promoted_in_place ... ok
test access::spoken_languages ... ignored, the parent test gives the application a private language

{SUMMARY}
"""


class WindowTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).absolute()
        self.windows = self.root / "Windows"
        (self.windows / "System32").mkdir(parents=True)
        self.git = self.root / "Program Files/Git/cmd"
        self.git.mkdir(parents=True)
        (self.git / "git.exe").touch()
        self.system = dict(SystemRoot=str(self.windows), PATH="untrusted", HOME="personal",
                           HERDR_NATIVE_LANG="ru", GIT_CONFIG_GLOBAL="personal")
        self.binary = self.root / "window-0123456789abcdef.exe"
        self.binary.write_bytes(b"fixture")

    def test_isolated_profile_search_path_and_logs(self):
        kernel, user = Mock(), Mock()
        output = runner.new_run(self.root)
        def launch(k, job, exe, cwd, env, stack, *, args, stdout):
            self.assertEqual((k, job, stack), (kernel, "job", "stack"))
            self.assertEqual(exe.read_bytes(), b"fixture")
            self.assertEqual(list(exe.parent.iterdir()), [exe])
            self.assertTrue(exe.is_relative_to(output))
            self.assertTrue(cwd.is_relative_to(output))
            self.assertEqual(env["PATH"].split(";"), list(map(str, [
                self.windows / "System32", self.windows, self.git])))
            self.assertEqual(env["TMP"], env["TEMP"])
            for key in ["TEMP", "HOME", "LOCALAPPDATA", "HERDR_APP_HOME", "HERDR_NATIVE_HOME"]:
                self.assertTrue(Path(env[key]).is_relative_to(output))
            self.assertNotIn("HERDR_NATIVE_LANG", env)
            self.assertNotIn("HERDR_NATIVE_DEFER_PROBES", env)
            self.assertEqual(env["LANG"], "en_US.UTF-8")
            self.assertEqual(env["GIT_CONFIG_GLOBAL"], "NUL")
            self.assertEqual(env["GIT_CONFIG_NOSYSTEM"], "1")
            isolated.assert_called_once_with(kernel, user, env["HC_SESSION"])
            self.assertEqual(stdout, output / "desk.log")
            stdout.write_text(LOG)
            stdout.with_suffix(".err").write_text("stderr")
            return "proc", 123
        with patch.object(runner.smoke, "isolated_job",
                          return_value=nullcontext(("desktop", "job", "stack"))) as isolated, \
                patch.object(runner.smoke, "launch", side_effect=launch), \
                patch.object(runner.smoke, "successful") as success:
            runner.run(self.binary, output, kernel, user, self.system)
            success.assert_called_once_with(kernel, "proc", runner.TIMEOUT_MS)
        self.assertEqual((output / "desk.err").read_text(), "stderr")
        self.assertEqual((output / "desk.log").read_text(), LOG)
        self.assertNotEqual(output, runner.new_run(self.root))

    def test_failed_process_still_checks_neighbor_after_the_job_and_keeps_logs(self):
        output = runner.new_run(self.root)
        def fail(k, job, exe, cwd, env, stack, *, args, stdout):
            stdout.write_text("partial")
            stdout.with_suffix(".err").write_text("failure")
            (Path(env["USERPROFILE"]) / ".config/herdr-app/settings.json").write_text("changed")
            return "proc", 123
        with patch.object(runner.smoke, "isolated_job",
                          return_value=nullcontext(("desktop", "job", "stack"))), \
                patch.object(runner.smoke, "launch", side_effect=fail), \
                patch.object(runner.smoke, "successful", side_effect=RuntimeError("exit 101")):
            with self.assertRaisesRegex(RuntimeError, "neighbor changed"):
                runner.run(self.binary, output, Mock(), Mock(), self.system)
        self.assertEqual((output / "desk.log").read_text(), "partial")
        self.assertEqual((output / "desk.err").read_text(), "failure")

    def test_rejects_git_worktrees_and_unrelated_binaries(self):
        (self.root / ".git").touch()
        with self.assertRaises(RuntimeError):
            runner.new_run(self.git)
        for name in ("herdr-app.exe", "window.exe", "window-other.exe"):
            path = self.root / name
            path.touch()
            with self.assertRaises(RuntimeError):
                runner.check_binary(path)

    def test_rejects_media_tools_and_missing_trusted_git(self):
        for folder in (self.windows, self.windows / "System32", self.git):
            for name in ("ffmpeg.exe", "ffprobe.exe", "ffplay.cmd"):
                tool = folder / name
                tool.touch()
                with self.assertRaises(RuntimeError):
                    runner.search_path(self.windows)
                tool.unlink()
        (self.git / "git.exe").unlink()
        with self.assertRaises(FileNotFoundError):
            runner.search_path(self.windows)

    def test_reparse_points_cannot_redirect_git_or_the_test_binary(self):
        original = Path.lstat
        for path, action in ((self.git, lambda: runner.search_path(self.windows)),
                             (self.git / "git.exe", lambda: runner.search_path(self.windows)),
                             (self.binary, lambda: runner.check_binary(self.binary))):
            def lstat(entry):
                if entry == path:
                    return Mock(st_mode=original(entry).st_mode, st_reparse_tag=0xA0000003)
                return original(entry)
            with patch.object(Path, "lstat", lstat), self.assertRaises(RuntimeError):
                action()

    def test_requires_complete_outer_result_with_executed_tests(self):
        self.assertEqual(runner.result(LOG), SUMMARY)
        for text in ("", "running 3 tests\n", LOG.replace("2 passed", "0 passed"),
                     LOG.replace("0 failed", "1 failed"), LOG.replace("3 tests", "5 tests"),
                     LOG + "test result: FAILED.\n", LOG.replace("0 filtered", "1 filtered")):
            with self.assertRaises(RuntimeError):
                runner.result(text)

    def test_feed_window_and_incomplete_desk_evidence_cannot_pass_as_desk(self):
        feed = f"""running 3 tests
test a_path_in_an_answer_opens_the_file_at_its_line ... ok
test a_step_that_read_a_file_opens_it ... ok
test words_are_selected_over_paragraphs ... ignored

{SUMMARY}
"""
        for other in (feed, f"running 3 tests\n{SUMMARY}\n",
                      LOG.replace("test shortcuts::", "test other::"),
                      LOG.replace("test workspace::", "test other::")):
            with self.subTest(other=other), self.assertRaises(RuntimeError):
                runner.result(other)

    def test_another_git_cannot_shadow_the_verified_executable(self):
        for folder in (self.windows / "System32", self.windows):
            shadow = folder / "git.exe"
            shadow.touch()
            with self.subTest(folder=folder), self.assertRaisesRegex(RuntimeError, "git.exe"):
                runner.search_path(self.windows)
            shadow.unlink()
