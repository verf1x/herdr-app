"""Guard checks only. No desktop, process creation or Win32 calls."""
import json
import struct
import tempfile
from contextlib import ExitStack, nullcontext
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, call, patch

import windows_smoke as smoke


def reparse_point(path, tag=0xA0000003):
    original = Path.lstat

    def lstat(entry):
        info = original(entry)
        if entry == path:
            return SimpleNamespace(st_mode=info.st_mode, st_reparse_tag=tag)
        return info

    return patch.object(Path, "lstat", lstat)


class CoreVersion(unittest.TestCase):
    def test_reads_version_only_from_a_successful_private_probe(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            core = root / "core/herdr-core.exe"
            env = {"HERDR_CORE_DIRS": str(core.parent)}
            stdout = root / "core-version.txt"
            for value, expected in (("hc 0.1.23\r\n", "0.1.23"), ("hc 0.2.0-rc.2\n", "0.2.0-rc.2")):
                with patch.object(smoke, "launch", return_value=("core", 42)) as launch:
                    with patch.object(smoke, "successful") as successful:
                        stdout.write_bytes(value.encode())
                        self.assertEqual(smoke.probe_core("kernel", "job", root, env, "stack"), expected)
                        launch.assert_called_once_with(
                            "kernel", "job", core, root, env, "stack",
                            args=("--version",), stdout=stdout,
                        )
                        successful.assert_called_once_with("kernel", "core", 10000)
            with patch.object(smoke, "launch", return_value=("core", 42)):
                with patch.object(smoke, "successful", side_effect=RuntimeError("exit 1")):
                    with self.assertRaisesRegex(RuntimeError, "exit 1"):
                        smoke.probe_core("kernel", "job", root, env, "stack")
                with patch.object(smoke, "successful"):
                    stdout.write_text("unrelated executable 0.1.23", encoding="utf8")
                    with self.assertRaisesRegex(RuntimeError, "Core version"):
                        smoke.probe_core("kernel", "job", root, env, "stack")


class Measurements(unittest.TestCase):
    def test_only_the_private_job_supplies_current_memory_not_peak(self):
        def query(job, kind, buffer, length, returned):
            self.assertEqual((job, kind, length), ("private", 28, 16))
            struct.pack_into("<QQ", buffer, 0, 5 << 30, 9 << 30)
            return True

        kernel = Mock(spec=["QueryInformationJobObject"])
        kernel.QueryInformationJobObject.side_effect = query
        self.assertEqual(smoke.job_memory(kernel, "private"), 5 << 30)
        kernel.QueryInformationJobObject.side_effect = None
        kernel.QueryInformationJobObject.return_value = False
        self.assertIsNone(smoke.job_memory(kernel, "private"))

    def test_package_probes_core_before_gui_and_keeps_startup_measurements(self):
        self.check_measurements("window.exe", packaged=True)

    def test_direct_build_keeps_startup_measurements_without_running_the_package_probe(self):
        self.check_measurements("herdr-app.exe", packaged=False)

    def test_reference_requires_render_receipt_in_classic_window(self):
        with patch("windows_kit_reference.rendered", return_value=True) as rendered:
            self.check_measurements("herdr-app.exe", packaged=False, reference=True)
            rendered.assert_called_once()
        with patch("windows_kit_reference.rendered", return_value=False):
            with self.assertRaisesRegex(RuntimeError, "JS Kit"):
                self.check_measurements("herdr-app.exe", packaged=False, reference=True)

    def test_reopen_checks_the_final_receipt_after_close_in_the_same_job(self):
        with patch("windows_kit_reference.rendered", return_value=True) as rendered:
            self.check_measurements("window.exe", packaged=True, reference=True, reopen=True)
            self.assertEqual(rendered.call_count, 2)
            self.assertEqual(rendered.call_args.kwargs["previous"], 1234)

    def test_native_reopen_checks_the_engine_and_resizes_twice(self):
        with patch.object(smoke, "wait_for_engine") as ready, patch.object(smoke, "resize_comparison") as resize:
            self.check_measurements("herdr-app.exe", packaged=False, native=True, reopen=True)
            self.assertEqual(ready.call_count, 2)
            self.assertEqual(resize.call_count, 2)

    def check_measurements(self, binary, packaged, reference=False, reopen=False, native=False):
        events = []
        kernel, user = Mock(), Mock()
        kernel.WaitForSingleObject.return_value = 258
        user.IsHungAppWindow.return_value = False

        def launch(kernel, job, app, root, env, stack, *, args=(), stdout=None):
            events.append(args[0] if args else "app")
            self.assertEqual((job, stack), ("job", "stack"))
            if not args and events.count("app") == 2:
                self.assertEqual(events[-2], "closed")
                self.assertEqual(json.loads((root / "settings.json").read_bytes())["saved"], True)
            if args == ("status",):
                stdout.write_text(json.dumps({"layout": "kit" if reference or native else "main", "overlays": [], "errors": []}))
            if args == ("--version",):
                self.assertEqual(app, root / "core/herdr-core.exe")
                stdout.write_text("hc 0.1.23\n")
            return "process", 42

        def counters(process, pointer, size):
            self.assertEqual(process, "process")
            events.append("working_set")
            self.assertEqual(size, struct.calcsize("@II8N"))
            self.assertEqual(struct.unpack_from("<I", smoke.c.string_at(pointer, size))[0], size)
            prefix = struct.pack("@II2N", size, 0, 789012, 456789)
            smoke.c.memmove(pointer, prefix, len(prefix))
            return True

        kernel.K32GetProcessMemoryInfo.side_effect = counters

        def memory(kernel, job):
            events.append("memory")
            return 987654

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = dict(HERDR_APP_HOME=tmp, HERDR_NATIVE_HOME=tmp, HC_SESSION="test",
                       HERDR_CORE_DIRS=str(root / "core"), LOCALAPPDATA=tmp)

            def success(kernel, proc, timeout):
                if timeout == 5000:
                    events.append("closed")
                    settings = root / "settings.json"
                    saved = json.loads(settings.read_bytes()) if settings.exists() else {}
                    self.assertEqual(saved.get("interface"), None if native else "classic")
                    settings.write_text(json.dumps({**saved, "saved": True}))
                    (root / "shared.json").write_text('{"test.kit.rendered":{"session":"test","at":1234}}')

            private = nullcontext(("desktop", "job", "stack"))
            with (
                patch.object(smoke.c, "WinDLL", create=True, side_effect=[user, kernel]),
                patch.object(smoke, "isolated_job", return_value=private) as job,
                patch.object(smoke, "window_for", return_value=(7, *smoke.COMPARISON_SIZE)),
                patch.object(smoke, "launch", side_effect=launch),
                patch.object(smoke, "job_memory", side_effect=memory),
                patch.object(smoke, "successful", side_effect=success),
                patch.object(smoke, "capture") as capture,
                patch("builtins.print"),
                patch.object(smoke.time, "sleep", side_effect=lambda n: events.append(n)),
                patch.object(smoke.time, "monotonic_ns", side_effect=[
                    100_000_000, 350_000_000, 4_425_000_000, 4_500_000_000,
                    5_000_000_000, 5_125_000_000, 9_125_000_000, 9_200_000_000,
                ]),
            ):
                mode = "reference" if reference else "kit" if native else "classic"
                smoke.smoke(root / binary, root, env, mode, root, "digest" if reference else None,
                            compare=native, reopen=reopen)
            job.assert_called_once()
            cycle = ["app", 4, "memory", "working_set", "status", "closed"]
            self.assertEqual(events, (["--version"] if packaged else []) + cycle * (2 if reopen else 1))
            if reopen:
                warm = json.loads((root / "reopen/metrics.json").read_bytes())
                self.assertEqual(warm["visible_ms"], 125)
                self.assertEqual(warm["launch"], "reopen")
                self.assertEqual(capture.call_args.args[-1], root / "reopen/window.bmp")
                self.assertTrue((root / "reopen-status.json").exists())
            metrics = json.loads((root / "metrics.json").read_text())
            self.assertEqual(metrics["mode"], mode)
            if reference:
                self.assertEqual(metrics["kitd_sha256"], "digest")
            self.assertEqual(metrics["visible_ms"], 250)
            self.assertEqual(metrics["status_elapsed_ms"], 4400)
            self.assertEqual(metrics["status_command_ms"], 75)
            self.assertEqual(metrics["test_wait_ms"], 4000)
            self.assertEqual(metrics["pre_status_job_memory_bytes"], 987654)
            self.assertEqual(metrics["pre_status_window_working_set_bytes"], 456789)
            if packaged:
                self.assertEqual(metrics["core_version"], "0.1.23")
            else:
                self.assertNotIn("core_version", metrics)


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

    def test_engine_must_change_an_artifact_for_a_reopened_window(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "engine.log").write_text("")
            (root / "journal.db").write_bytes(b"journal")
            (root / "run").mkdir()
            (root / "run/engine").touch()
            before = smoke.engine_artifacts(root, root)
            check = Mock()
            with patch.object(smoke.time, "monotonic", side_effect=[0, 30]), \
                    self.assertRaisesRegex(RuntimeError, "fresh response"):
                smoke.wait_for_engine(root, root, check, before)
            (root / "journal.db").write_bytes(b"new journal")
            with patch.object(smoke.time, "monotonic", return_value=0):
                smoke.wait_for_engine(root, root, check, before)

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

    def test_comparison_refuses_a_replaced_or_unresized_window(self):
        from unittest.mock import Mock
        user = Mock()
        window = (17, 1196, 788)
        smoke.resize_comparison(user, lambda: window)
        self.assertEqual(user.SetWindowPos.call_args.args[4:6], (1196, 788))
        for after in [(17, 1296, 828), (18, 1196, 788)]:
            with self.assertRaises(RuntimeError):
                smoke.resize_comparison(user, Mock(side_effect=[window, after]))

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


class LaunchPaths(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.manifest = {
            "format": 2, "repo": "verf1x/herdr-app", "tag": "v1.2.3",
            "target": "herdr-desktop-windows-x64.zip", "wire": 58,
        }

    def package(self):
        for name in (
            "bin/window.exe", "bin/herdr-desktop.exe", "bin/herdr-native-engine.exe",
            "THIRD-PARTY-NOTICES", "core/herdr-core.exe", "core/LICENSE",
            "core/THIRD-PARTY-NOTICES", "core/conpty/conpty.dll",
            "core/conpty/x64/OpenConsole.exe",
        ):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"fixture")
        (self.root / "build.json").write_text(json.dumps(self.manifest), encoding="utf8")
        return self.root / "bin/window.exe"

    def test_selects_the_window_and_core_from_the_candidate_zip_layout(self):
        app = self.package()
        for mode in ("classic", "kit-local"):
            self.assertEqual(smoke.launch_paths(app, None, mode), (app, self.root / "core"))
        self.assertEqual(
            smoke.launch_paths(app, self.root / "core", "kit"), (app, self.root / "core")
        )
        with self.assertRaisesRegex(RuntimeError, "bundled core"):
            smoke.launch_paths(app, self.root / "bin", "kit")

    def test_window_exe_is_accepted_only_under_bin(self):
        self.package()
        app = self.root / "window.exe"
        app.write_bytes(b"fixture")
        with self.assertRaisesRegex(RuntimeError, "bin/window.exe"):
            smoke.launch_paths(app, None, "kit")

    def test_required_zip_files_are_ordinary_and_nonempty(self):
        app = self.package()
        for name in ("bin/window.exe", "bin/herdr-native-engine.exe", "bin/herdr-desktop.exe",
                     "build.json", "core/herdr-core.exe",
                     "core/conpty/conpty.dll", "core/conpty/x64/OpenConsole.exe",
                     "THIRD-PARTY-NOTICES", "core/LICENSE", "core/THIRD-PARTY-NOTICES"):
            with self.subTest(name=name):
                path = self.root / name
                path.unlink()
                with self.assertRaisesRegex(RuntimeError, "Required package file"):
                    smoke.launch_paths(app, None, "classic")
                path.touch()
                with self.assertRaisesRegex(RuntimeError, "Required package file"):
                    smoke.launch_paths(app, None, "classic")
                path.write_bytes(b"fixture")
                if name == "build.json":
                    path.write_text(json.dumps(self.manifest), encoding="utf8")
        manifest = self.root / "build.json"
        with reparse_point(manifest), self.assertRaisesRegex(RuntimeError, "Required package file"):
            smoke.launch_paths(app, None, "kit")
        with reparse_point(self.root / "core/conpty"), self.assertRaisesRegex(RuntimeError, "profile link"):
            smoke.launch_paths(app, None, "kit")

    def test_manifest_belongs_to_a_windows_format_two_candidate(self):
        app = self.package()
        manifest = self.root / "build.json"
        for key, value in (
            ("format", 1), ("format", 2.0), ("repo", "other/herdr-app"),
            ("target", "herdr-desktop-linux-x64.zip"), ("wire", 0), ("wire", True),
            ("tag", "v1.2.3-rc.1"), ("tag", "../v1.2.3"),
        ):
            with self.subTest(key=key, value=value):
                manifest.write_text(json.dumps(dict(self.manifest, **{key: value})), encoding="utf8")
                with self.assertRaisesRegex(RuntimeError, "build.json"):
                    smoke.launch_paths(app, None, "classic")
        manifest.write_bytes(b" " * 4096 + json.dumps(self.manifest).encode())
        with self.assertRaisesRegex(RuntimeError, "build.json"):
            smoke.launch_paths(app, None, "kit")
        manifest.write_text('{"format": 1, ' + json.dumps(self.manifest)[1:], encoding="utf8")
        with self.assertRaisesRegex(RuntimeError, "build.json"):
            smoke.launch_paths(app, None, "kit")

    def test_direct_herdr_app_still_uses_an_explicit_core(self):
        app = self.root / "herdr-app.exe"
        core = self.root / "core"
        app.write_bytes(b"fixture")
        core.mkdir()
        (core / "herdr-core.exe").write_bytes(b"fixture")
        self.assertEqual(smoke.launch_paths(app, core, "classic"), (app, core))
        with self.assertRaisesRegex(RuntimeError, "--core"):
            smoke.launch_paths(app, None, "classic")
        with self.assertRaisesRegex(RuntimeError, "native engine"):
            smoke.launch_paths(app, core, "kit")
        app.with_name("herdr-native-engine.exe").write_bytes(b"fixture")
        self.assertEqual(smoke.launch_paths(app, core, "kit"), (app, core))


class NeighborTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name) / 'data'
        self.root.mkdir()
        self.local = Path(scratch.name) / "system"
        self.local.mkdir()
        self.env = smoke.environment(self.root, self.local, self.root, "kit-local",
                                     {"SystemRoot": str(self.root)})
        self.other = Path(self.env["USERPROFILE"]) / ".config" / "herdr-app"

    def test_default_profile_is_separate_and_stays_intact(self):
        with smoke.guard_neighbor(self.root, self.env):
            self.assertTrue((self.other / "keys.json").is_file())
            self.assertEqual(json.loads((self.other / "settings.json").read_bytes())["interface"],
                             "classic")
            (Path(self.env["HERDR_APP_HOME"]) / "keys.json").write_bytes(b"edited")

    def test_overwritten_neighbor_keys_fail(self):
        with self.assertRaisesRegex(RuntimeError, "neighbor changed"):
            with smoke.guard_neighbor(self.root, self.env):
                (self.other / "keys.json").write_bytes(b"{}")

    def test_secret_in_native_journal_fails(self):
        with self.assertRaisesRegex(RuntimeError, "marker"):
            with smoke.guard_neighbor(self.root, self.env):
                fixture = json.loads((self.other / "shared.json").read_bytes())["desk19"]
                journal = Path(self.env["HERDR_NATIVE_HOME"]) / "journal.db"
                journal.write_bytes(b"\xff" + fixture["token"].encode("utf-16-le"))

    def test_project_in_local_filename_fails(self):
        with self.assertRaisesRegex(RuntimeError, "marker"):
            with smoke.guard_neighbor(self.root, self.env):
                fixture = json.loads((self.other / "shared.json").read_bytes())["desk19"]
                (Path(self.env["HERDR_APP_HOME"]) / Path(fixture["project"]).name).touch()

    def test_junction_in_profile_root_is_rejected_before_creating_fixture(self):
        with reparse_point(self.root), self.assertRaisesRegex(RuntimeError, "profile link"):
            with smoke.guard_neighbor(self.root, self.env):
                self.fail("entered a linked profile")
        self.assertFalse(self.other.exists())

    def test_replaced_local_root_is_rejected_before_traversal(self):
        with ExitStack() as stack, self.assertRaisesRegex(RuntimeError, "profile link"):
            with smoke.guard_neighbor(self.root, self.env):
                stack.enter_context(reparse_point(self.local))

    def test_windows_socket_is_skipped(self):
        with ExitStack() as stack, smoke.guard_neighbor(self.root, self.env):
            entry = Path(self.env["HERDR_NATIVE_HOME"]) / "engine"
            entry.write_text("desk19-fake-secret")
            stack.enter_context(reparse_point(entry, tag=0x80000023))


class EvidenceTests(unittest.TestCase):
    def test_existing_evidence_junction_is_rejected_before_allocating_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            evidence = Path(tmp) / ".evidence"
            evidence.mkdir()
            with reparse_point(evidence), patch.object(smoke.tempfile, "mkdtemp") as allocate:
                with self.assertRaisesRegex(RuntimeError, "profile link"):
                    smoke.evidence_output(evidence)
                allocate.assert_not_called()

    def test_linked_output_parent_is_rejected_before_writing(self):
        with tempfile.TemporaryDirectory() as tmp:
            evidence = Path(tmp) / ".evidence"
            output = evidence / "run"
            output.mkdir(parents=True)
            image = output / "window.bmp"
            with reparse_point(evidence), self.assertRaisesRegex(RuntimeError, "profile link"):
                smoke.write_artifact(image, b"example")
            self.assertFalse(image.exists())

    def test_existing_artifact_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as tmp:
            image = Path(tmp) / "window.bmp"
            image.write_bytes(b"existing")
            with self.assertRaises(FileExistsError):
                smoke.write_artifact(image, b"example")
            self.assertEqual(image.read_bytes(), b"existing")


if __name__ == "__main__":
    unittest.main()
