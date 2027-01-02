"""Run one Windows smoke check on a new, never activated desktop."""
import argparse
import ctypes as c
from ctypes import wintypes as w
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import tempfile
import time
import uuid


AF_UNIX_TAG = 0x80000023
PACKAGE_FILES = (
    "build.json", "THIRD-PARTY-NOTICES", "bin/window.exe", "bin/herdr-desktop.exe",
    "bin/herdr-native-engine.exe", "core/herdr-core.exe", "core/LICENSE",
    "core/THIRD-PARTY-NOTICES", "core/conpty/conpty.dll",
    "core/conpty/x64/OpenConsole.exe",
)


class Startup(c.Structure):
    _fields_ = [
        ("cb", w.DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR),
        ("title", w.LPWSTR), ("coords", w.DWORD * 7), ("flags", w.DWORD),
        ("show", w.WORD), ("n", w.WORD), ("data", w.LPVOID),
        ("handles", w.HANDLE * 3),
    ]


class Info(c.Structure):
    _fields_ = [("proc", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]


def require(value, message):
    if not value:
        raise RuntimeError(message)


def checked(value):
    if not value:
        raise c.WinError(c.get_last_error())
    return value


def is_link(info):
    return bool(stat.S_ISLNK(info.st_mode) or getattr(info, "st_reparse_tag", 0)
                or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)


def plain_directory(path):
    for folder in (*reversed(path.parents), path):
        info = folder.lstat()
        require(not is_link(info), f"Unexpected profile link: {folder}")
        require(stat.S_ISDIR(info.st_mode), f"Expected a directory: {folder}")


def evidence_output(evidence):
    plain_directory(evidence.parent)
    evidence.mkdir(exist_ok=True)
    plain_directory(evidence)
    output = Path(tempfile.mkdtemp(prefix="windows-smoke-", dir=evidence))
    plain_directory(output)
    return output


def write_artifact(path, data):
    plain_directory(path.parent)
    with path.open("xb") as file:
        file.write(data)


def package_manifest(path):
    def fields(pairs):
        record = dict(pairs)
        if len(record) != len(pairs):
            raise ValueError("duplicate field")
        return record

    with path.open("rb") as file:
        raw = file.read(4097)
    require(len(raw) <= 4096, "Package build.json is too large")
    try:
        data = json.loads(raw.decode("utf8"), object_pairs_hook=fields)
    except ValueError as error:
        raise RuntimeError("Invalid package build.json") from error
    require(isinstance(data, dict), "Invalid package build.json")
    tag = data.get("tag")
    release = isinstance(tag, str) and len(tag) <= 100 and re.fullmatch(
        r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag
    )
    wire = data.get("wire")
    require(
        type(data.get("format")) is int and data["format"] == 2
        and data.get("repo") == "verf1x/herdr-app"
        and data.get("target") in ("herdr-desktop-windows-x64.zip", "herdr-desktop-windows-arm64.zip")
        and release and all(int(part) < 1 << 64 for part in release.groups())
        and type(wire) is int and 0 < wire < 1 << 32,
        "Expected a Windows format-2 release candidate in build.json",
    )


def launch_paths(app, core, mode):
    if app.name.lower() == "herdr-app.exe":
        app = app.resolve(strict=True)
        require(app.name.lower() == "herdr-app.exe" and app.is_file(), "Expected herdr-app.exe")
        require(core is not None, "Direct herdr-app.exe launch requires --core")
        core = core.resolve(strict=True)
        require((core / "herdr-core.exe").is_file(), "Missing herdr-core.exe")
        if mode.startswith("kit"):
            require(app.with_name("herdr-native-engine.exe").is_file(), "Missing native engine")
        return app, core

    # Keep these paths lexical until the directory and file checks have
    # rejected junctions and links in the unpacked candidate.
    app = app.absolute()
    require(app.name == "window.exe" and app.parent.name == "bin",
            "Expected herdr-app.exe or bin/window.exe from an unpacked format-2 candidate")
    root = app.parent.parent
    bundled = root / "core"
    require(core is None or core.absolute() == bundled, "Use only the candidate's bundled core")
    for name in PACKAGE_FILES:
        path = root / name
        plain_directory(path.parent)
        try:
            info = path.lstat()
        except FileNotFoundError as error:
            raise RuntimeError(f"Required package file is missing: {name}") from error
        require(not is_link(info) and stat.S_ISREG(info.st_mode) and info.st_size > 0,
                f"Required package file must be ordinary and nonempty: {name}")
    package_manifest(root / "build.json")
    return app, bundled


def environment(root, local, core, mode, system):
    plain_directory(root)
    plain_directory(local)
    session = "HerdrCheck" + uuid.uuid4().hex
    env = {key: system[key] for key in (
        "SystemRoot", "WINDIR", "COMSPEC", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS"
    ) if key in system}
    windows = Path(system["SystemRoot"])
    require(";" not in str(core), "Invalid core search path")
    for key in ("APPDATA", "HERDR_APP_HOME", "HERDR_NATIVE_HOME", "TEMP",
                "USERPROFILE", "CODEX_HOME", "CLAUDE_CONFIG_DIR"):
        path = (local if key == "HERDR_APP_HOME" and mode.endswith("local") else root) / key
        path.mkdir()
        env[key] = str(path)
    env.update(
        LOCALAPPDATA=str(local), HOME=env["USERPROFILE"], TMP=env["TEMP"],
        HC_SESSION=session, HERDR_CORE_SESSION=session, HERDR_CORE_DIRS=str(core),
        HERDR_APP_NO_UPDATE="1", HERDR_NATIVE_DEFER_PROBES="1", HERDR_NATIVE_LANG="ru",
        PATH=f"{core};{windows / 'System32'};{windows}", SystemDrive=windows.drive,
        USERNAME="Fixture", USERDOMAIN="Fixture", COMPUTERNAME="Fixture",
        PATHEXT=".COM;.EXE;.BAT;.CMD", OS="Windows_NT",
    )
    return env


@contextmanager
def guard_neighbor(root, env):
    # The default config location if HERDR_APP_HOME were ignored (src/mods.rs).
    neighbor = Path(env["USERPROFILE"]) / ".config" / "herdr-app"
    local = Path(env["LOCALAPPDATA"])
    plain_directory(root)
    plain_directory(local)
    plain_directory(neighbor.parent.parent)
    neighbor.parent.mkdir(exist_ok=True)
    plain_directory(neighbor.parent)
    neighbor.mkdir()
    project = "desk19-private-project"
    fixture = dict(project=str(neighbor.parent / project), machine="desk19-personal-machine",
                   trusted="desk19-trusted-device", token="desk19-fake-secret")
    files = {
        "settings.json": b'{"interface":"classic"}',
        "keys.json": b'{"global":{"ctrl-shift-k":"space.new"}}',
        "shared.json": json.dumps({"desk19": fixture}).encode(),
    }
    for name, data in files.items():
        (neighbor / name).write_bytes(data)
    yield

    # Inspect only the two disposable trees after the job has drained.
    markers = (project, fixture["token"], fixture["machine"], fixture["trusted"])
    needles = [m.encode(codec) for m in markers for codec in ("utf8", "utf-16-le")]

    def inspect(folder):
        for path in folder.iterdir():
            info = path.lstat()
            # Windows AF_UNIX sockets can survive the job. Never open them
            # or follow reparse points into another profile.
            if path == neighbor:
                require(not is_link(info) and stat.S_ISDIR(info.st_mode), "DESK-19 neighbor changed")
                require({p.name for p in path.iterdir()} == set(files), "DESK-19 neighbor changed")
                for name, expected in files.items():
                    entry = path / name
                    entry_info = entry.lstat()
                    require(not is_link(entry_info) and stat.S_ISREG(entry_info.st_mode)
                            and entry.read_bytes() == expected, "DESK-19 neighbor changed")
                continue
            require(not any(m in path.name for m in markers), "DESK-19 marker in filename")
            if getattr(info, "st_reparse_tag", 0) == AF_UNIX_TAG:
                continue
            require(not is_link(info), "Unexpected profile link")
            if stat.S_ISDIR(info.st_mode):
                inspect(path)
            elif stat.S_ISREG(info.st_mode):
                data = path.read_bytes()
                require(not any(n in data for n in needles), "DESK-19 marker in profile")

    for folder in (root, local):
        plain_directory(folder)
        inspect(folder)
    require(neighbor.is_dir(), "DESK-19 neighbor changed")


def resume_owned(kernel, job, process, thread):
    # The process cannot create children before assignment. On failure it is
    # still suspended and only its original process handle is terminated.
    try:
        checked(kernel.AssignProcessToJobObject(job, process))
        require(kernel.ResumeThread(thread) == 1, "Could not resume a suspended test process")
    except BaseException:
        kernel.TerminateProcess(process, 1)
        raise


def launch(kernel, job, app, root, env, stack, *, args=(), stdout=None):
    import msvcrt
    si = Startup()
    si.cb = c.sizeof(si)
    si.desktop = env["HC_SESSION"]
    require(si.desktop.startswith("HerdrCheck") and si.desktop == env["HERDR_CORE_SESSION"],
            "Missing private session")
    block = c.create_unicode_buffer("\0".join(
        f"{key}={env[key]}" for key in sorted(env, key=str.upper)
    ) + "\0")
    flags = 0x404  # CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT
    pi = Info()
    with ExitStack() as streams:
        if stdout is not None:
            flags |= 0x08000000  # CREATE_NO_WINDOW
            si.flags = 0x100  # STARTF_USESTDHANDLES
            for index, (file, mode) in enumerate([
                (os.devnull, "rb"), (stdout, "xb"), (stdout.with_suffix(".err"), "xb")
            ]):
                stream = streams.enter_context(open(file, mode))
                os.set_inheritable(stream.fileno(), True)
                si.handles[index] = msvcrt.get_osfhandle(stream.fileno())
        cmd = c.create_unicode_buffer(subprocess.list2cmdline([str(app), *args]))
        checked(kernel.CreateProcessW(str(app), cmd, None, None, stdout is not None, flags,
                                     block, str(root), c.byref(si), c.byref(pi)))
        proc, thread = w.HANDLE(pi.proc), w.HANDLE(pi.thread)
        stack.callback(kernel.CloseHandle, proc)
        streams.callback(kernel.CloseHandle, thread)
        resume_owned(kernel, job, proc, thread)
    return proc, pi.pid


@contextmanager
def isolated_job(kernel, user, name):
    with ExitStack() as stack:
        desktop = w.HANDLE(checked(user.CreateDesktopW(name, None, None, 0, 0x1ff, None)))
        stack.callback(user.CloseDesktop, desktop)
        job = w.HANDLE(checked(kernel.CreateJobObjectW(None, None)))
        stack.callback(kernel.CloseHandle, job)
        # Win64 JOBOBJECT_EXTENDED_LIMIT_INFORMATION. Never allow breakaway.
        limits = c.create_string_buffer(144)
        struct.pack_into("<I", limits, 16, 0x2000)  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        checked(kernel.SetInformationJobObject(job, 9, limits, c.sizeof(limits)))
        try:
            yield desktop, job, stack
        finally:
            checked(kernel.TerminateJobObject(job, 1))
            # Wait for the last descendant to release its private files.
            accounting = c.create_string_buffer(48)
            for _ in range(100):
                checked(kernel.QueryInformationJobObject(job, 1, accounting, 48, None))
                if struct.unpack_from("<I", accounting, 40)[0] == 0:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError("The test job did not drain")


def window_for(user, desktop, pid):
    found = []

    @c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def visit(handle, _):
        hwnd = w.HWND(handle)
        owner, rect = w.DWORD(), w.RECT()
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if (owner.value == pid and user.IsWindowVisible(hwnd)
                and user.GetWindowRect(hwnd, c.byref(rect))):
            width, height = rect.right - rect.left, rect.bottom - rect.top
            if width > 180 and height > 120:
                found.append((handle, width, height))
        return 1

    user.EnumDesktopWindows(desktop, visit, 0)
    return max(found, key=lambda row: row[1] * row[2], default=None)


def verify_window(expected, current, running):
    require(running and current and current[0] == expected[0],
            "Test window or process changed, refusing to act")


COMPARISON_SIZE = (1196, 788)


def resize_comparison(user, owned):
    before = owned()
    # Do not move, reorder or activate the window on its private desktop.
    checked(user.SetWindowPos(w.HWND(before[0]), None, 0, 0, *COMPARISON_SIZE, 0x0016))
    require(owned() == (before[0], *COMPARISON_SIZE), "Comparison window was replaced or not resized")


def capture(user, hwnd, width, height, output):
    gdi = c.WinDLL("gdi32", use_last_error=True)
    for func in (user.GetDC, gdi.CreateCompatibleDC, gdi.CreateCompatibleBitmap, gdi.SelectObject):
        func.restype = w.HANDLE
    with ExitStack() as stack:
        dc = w.HANDLE(checked(user.GetDC(hwnd)))
        stack.callback(user.ReleaseDC, hwnd, dc)
        mem = w.HANDLE(checked(gdi.CreateCompatibleDC(dc)))
        stack.callback(gdi.DeleteDC, mem)
        bitmap = w.HANDLE(checked(gdi.CreateCompatibleBitmap(dc, width, height)))
        stack.callback(gdi.DeleteObject, bitmap)
        previous = w.HANDLE(checked(gdi.SelectObject(mem, bitmap)))
        try:
            checked(user.PrintWindow(hwnd, mem, 2))
        finally:
            checked(gdi.SelectObject(mem, previous))
        pixels = c.create_string_buffer(width * height * 4)
        head = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 32, 0, len(pixels), 0, 0, 0, 0)
        lines = gdi.GetDIBits(mem, bitmap, 0, height, pixels, c.create_string_buffer(head), 0)
        require(lines == height and len(set(pixels.raw[::4])) > 1, "Incomplete or blank window")
        write_artifact(output, struct.pack("<2sIII", b"BM", 54 + len(pixels), 0, 54) + head + pixels.raw)


def successful(kernel, proc, timeout):
    require(kernel.WaitForSingleObject(proc, timeout) == 0, "Test process timed out")
    code = w.DWORD()
    checked(kernel.GetExitCodeProcess(proc, c.byref(code)))
    require(code.value == 0, f"Test process exited with {code.value}")


def probe_core(kernel, job, root, env, stack):
    core = Path(env["HERDR_CORE_DIRS"]) / "herdr-core.exe"
    stdout = root / "core-version.txt"
    proc, _ = launch(kernel, job, core, root, env, stack, args=("--version",), stdout=stdout)
    successful(kernel, proc, 10000)
    output = stdout.read_text(encoding="utf8").strip()
    version = re.fullmatch(r"hc ([0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?)", output)
    require(version, "Unexpected bundled Core version output")
    return version.group(1)


def engine_artifacts(native, local):
    paths = [native / "engine.log", native / "journal.db", native / "run", *local.glob(".hn-*")]
    result = {}
    for path in paths:
        try:
            info = path.stat()
        except FileNotFoundError:
            result[str(path)] = None
        else:
            result[str(path)] = (info.st_mtime_ns, info.st_size, stat.S_ISDIR(info.st_mode))
    return result


def wait_for_engine(native, local, owned, before=None):
    deadline = time.monotonic() + 20
    while True:
        owned()
        log = native / "engine.log"
        if log.is_file():
            lines = log.read_text(encoding="utf8", errors="replace").splitlines()
            for i, line in enumerate(lines):
                if "Error:" in line:
                    detail = " ".join(lines[i:i + 5])[:400]
                    raise RuntimeError(f"Engine reported an error: {detail}")
        sockets = [native / "run", *local.glob(".hn-*")]
        journal = native / "journal.db"
        if (log.is_file() and journal.is_file() and journal.stat().st_size
                and any((p / "engine").exists() for p in sockets)):
            if before is not None and engine_artifacts(native, local) == before:
                require(time.monotonic() < deadline,
                        "Engine did not produce a fresh response for this window")
                time.sleep(0.2)
                continue
            return
        require(time.monotonic() < deadline, "Missing private log, journal or engine socket")
        time.sleep(0.2)


def window_working_set(kernel, proc):
    # PROCESS_MEMORY_COUNTERS starts with two DWORDs, then peak and current SIZE_T.
    size = struct.calcsize("@II8N")
    counters = c.create_string_buffer(size)
    struct.pack_into("@I", counters, 0, size)
    if not kernel.K32GetProcessMemoryInfo(proc, counters, size):
        return None
    return struct.unpack_from("@II2N", counters)[3]


def job_memory(kernel, job):
    # JobObjectMemoryUsageInformation: current and peak job commit, in bytes.
    # Older systems may reject this class. Never fall back to a process scan.
    usage = c.create_string_buffer(16)
    if not kernel.QueryInformationJobObject(job, 28, usage, c.sizeof(usage), None):
        return None
    return struct.unpack_from("<Q", usage)[0]


def smoke(app, root, env, mode, output, kitd_sha256=None, compare=False, reopen=False):
    user = c.WinDLL("user32", use_last_error=True)
    kernel = c.WinDLL("kernel32", use_last_error=True)
    user.CreateDesktopW.restype = kernel.CreateJobObjectW.restype = w.HANDLE
    kernel.ResumeThread.restype = w.DWORD
    profile = Path(env["HERDR_APP_HOME"])
    native = Path(env["HERDR_NATIVE_HOME"])
    reference = mode == "reference"
    require(reference == bool(kitd_sha256), "Missing or unexpected reference engine")
    classic = reference or mode.startswith("classic")
    if classic:
        (profile / "settings.json").write_text('{"interface":"classic"}', encoding="utf8")
    keys = b'{"global":{"ctrl-shift-j":"space.new"}}'
    (profile / "keys.json").write_bytes(keys)

    def measure(destination, *, second=False):
        engine_before = engine_artifacts(native, Path(env["LOCALAPPDATA"])) if not classic else None
        previous = None
        if reference:
            import windows_kit_reference as kit
            if second:
                # The first window may have redrawn after status. Read the
                # final persisted receipt only once its process has exited.
                previous = kit.receipt(env)
                require(previous is not None, "Missing first JS Kit receipt")
        start = time.monotonic_ns()
        proc, pid = launch(kernel, job, app, root, env, stack)
        poll_ms = 25 if compare else 250
        for _ in range(20000 // poll_ms):
            require(kernel.WaitForSingleObject(proc, poll_ms) == 258, "Window process exited early")
            first = window_for(user, desktop, pid)
            if first:
                visible = time.monotonic_ns()
                break
        else:
            raise RuntimeError("No visible test window within 20 seconds")

        def owned():
            current = window_for(user, desktop, pid)
            verify_window(first, current, kernel.WaitForSingleObject(proc, 0) == 258)
            return current

        if compare:
            resize_comparison(user, owned)
        test_wait = 4
        time.sleep(test_wait)
        hwnd = w.HWND(owned()[0])
        require(not user.IsHungAppWindow(hwnd), "Window unresponsive")
        require((profile / "keys.json").read_bytes() == keys, "Edited keys were replaced")
        if compare:
            require(owned()[1:] == COMPARISON_SIZE, "Comparison dimensions changed")
        memory = job_memory(kernel, job)
        working_set = window_working_set(kernel, proc)
        before_status = time.monotonic_ns()
        status_file = root / ("reopen-status.json" if second else "status.json")
        status, _ = launch(kernel, job, app, root, env, stack, args=("status",), stdout=status_file)
        successful(kernel, status, 10000)
        completed = time.monotonic_ns()
        state = json.loads(status_file.read_bytes())
        require(state["layout"] == ("main" if classic and not reference else "kit"), "Wrong layout")
        require(not state.get("errors"), "Window reported errors")
        if reference:
            require(state.get("errors") == [] and state.get("overlays") == [] and kit.rendered(env, previous=previous),
                    "JS Kit chat did not render with the private engine or an overlay obscured it")
        elif not classic:
            wait_for_engine(native, Path(env["LOCALAPPDATA"]), owned, engine_before)
        _, width, height = owned()
        capture(user, hwnd, width, height, destination / "window.bmp")
        owned()
        checked(user.PostMessageW(hwnd, 0x10, 0, 0))  # WM_CLOSE
        successful(kernel, proc, 5000)
        metrics = {
            "mode": mode,
            "poll_ms": poll_ms,
            "window_size": [width, height],
            "visible_ms": (visible - start) / 1_000_000,
            "status_elapsed_ms": (completed - start) / 1_000_000,
            "status_command_ms": (completed - before_status) / 1_000_000,
            "test_wait_ms": test_wait * 1000,
            "pre_status_job_memory_bytes": memory,
            "pre_status_window_working_set_bytes": working_set,
        }
        if reference:
            metrics.update(kitd_sha256=kitd_sha256, kit_mod_sha256=kit.MOD_SHA256, kit_mod_revision="123d489")
        if core_version is not None:
            metrics["core_version"] = core_version
        if reopen:
            metrics["launch"] = "reopen" if second else "first"
        encoded = json.dumps(metrics)
        write_artifact(destination / "metrics.json", (encoded + "\n").encode("utf8"))
        print(encoded)
        print(f"{mode}: {width}x{height}, {state['layout']}, closed normally. {destination}")

    core_version = None
    with isolated_job(kernel, user, env["HC_SESSION"]) as (desktop, job, stack):
        if app.name == "window.exe":
            core_version = probe_core(kernel, job, root, env, stack)
        measure(output)
        if reopen:
            destination = output / "reopen"
            plain_directory(output)
            destination.mkdir()
            measure(destination, second=True)


def cleanup_profile(directory):
    # The test job has drained, but Windows may still hold the SQLite WAL.
    # Never suppress persistent failures or retry unrelated access errors.
    for attempt in range(11):
        try:
            directory.cleanup()
            return
        except PermissionError as error:
            if getattr(error, "winerror", None) != 32 or attempt == 10:
                raise
            time.sleep(0.2)


@contextmanager
def temporary_profile(**options):
    directory = tempfile.TemporaryDirectory(**options)
    try:
        yield directory.name
    finally:
        cleanup_profile(directory)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="herdr-app.exe or bin/window.exe of an unpacked candidate")
    parser.add_argument("mode", choices=["kit", "classic", "kit-local", "classic-local", "reference"])
    parser.add_argument("--core", type=Path, help="directory with herdr-core.exe (required for herdr-app.exe)")
    parser.add_argument("--reopen", action="store_true", help="repeat after normal close with the same profile and job")
    parser.add_argument("--compare", action="store_true", help="poll every 25 ms and resize after visibility for memory comparison")
    parser.add_argument("--kit-mod", type=Path, help="reference only: 123d489 herdr/mods/kit")
    parser.add_argument("--kitd", type=Path, help="reference only: trusted 123d489 herdr-kitd.exe")
    args = parser.parse_args()
    if args.mode == "reference":
        require(args.kit_mod and args.kitd, "reference requires --kit-mod and --kitd")
    else:
        require(not args.kit_mod and not args.kitd, "Kit sources are only for reference mode")
    require(os.name == "nt" and c.sizeof(c.c_void_p) == 8, "Requires 64-bit Windows Python")
    app, core = launch_paths(args.app, args.core, args.mode)
    evidence = Path(__file__).resolve().parents[1] / ".evidence"
    output = evidence_output(evidence)
    print("Evidence:", output, flush=True)
    with temporary_profile(prefix="hn-") as tmp:
        local = Path(tmp).absolute()
        require(local.drive.lower() == Path(os.environ["SystemRoot"]).drive.lower(),
                "TEMP must point to a short path on the system drive")
        with temporary_profile(prefix="profile-", dir=output) as scratch:
            env = environment(Path(scratch), local, core, args.mode, os.environ)
            with guard_neighbor(Path(scratch), env):
                digest = None
                if args.mode == "reference":
                    import windows_kit_reference as kit
                    digest = kit.prepare(env, args.kit_mod, args.kitd)
                smoke(app, Path(scratch), env, args.mode, output, digest, args.compare, args.reopen)
            print('DESK-19: neighbor unchanged, no synthetic markers copied')


if __name__ == "__main__":
    main()
