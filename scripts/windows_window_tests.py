"""Run a built desk window test binary on a private Windows desktop.

PowerShell, from the repository root (use an existing scratch parent outside Git):
  cargo test --locked -p desk --test window --no-run
  python scripts/windows_window_tests.py target/debug/deps/window-0123456789abcdef.exe --scratch D:/Temp

Use the exact executable printed by Cargo. The new directory printed before
launch keeps desk.log and desk.err even if the run fails. Requires 64-bit
Python and Git for Windows installed in Program Files on the system drive.
"""
import argparse
import ctypes as c
from ctypes import wintypes as w
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile

import windows_smoke as smoke
from windows_smoke import require


TIMEOUT_MS = 15 * 60 * 1000


def regular_file(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and not smoke.is_link(info), f"Expected a plain file: {path}")


def check_binary(path):
    require(re.fullmatch(r"window-[0-9a-f]{16}\.exe", path.name), "Expected Cargo's window-<hash>.exe")
    smoke.plain_directory(path.parent)
    regular_file(path)


def new_run(parent):
    smoke.plain_directory(parent)
    for folder in (parent, *parent.parents):
        try:
            (folder / ".git").lstat()
        except FileNotFoundError:
            continue
        raise RuntimeError(f"Choose scratch outside the Git worktree at {folder}")
    output = Path(tempfile.mkdtemp(prefix="desk-test-", dir=parent))
    smoke.plain_directory(output)
    return output


def search_path(windows):
    # Never discover git.exe from the caller's PATH or the build tree.
    git = windows.parent / "Program Files/Git/cmd"
    folders = (windows / "System32", windows, git)
    for folder in folders:
        smoke.plain_directory(folder)
        require(";" not in str(folder), "Invalid search path")
        # Windows can search system directories before PATH.
        tools = ("ffmpeg", "ffprobe", "ffplay")
        if folder != git:
            tools += ("git",)
        for tool in tools:
            for extension in (".exe", ".com", ".cmd", ".bat"):
                require(not (folder / (tool + extension)).exists(), f"Unexpected {tool}{extension} in {folder}")
    regular_file(git / "git.exe")
    return ";".join(map(str, folders))


# Cargo also produces window-<hash>.exe for feed. Require two ordinary
# (non-ignored) tests from independent modules of desk's window suite.
DESK_TESTS = (
    "shortcuts::the_two_columns_lead_to_all_active_keys_and_back",
    "workspace::no_project_starts_in_its_own_folder_and_can_be_promoted_in_place",
)


def result(log):
    lines = log.strip().splitlines()
    count = lines and re.fullmatch(r"running (\d+) tests?", lines[0])
    summary = lines and re.fullmatch(
        r"test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; 0 measured; 0 filtered out; finished in .+",
        lines[-1],
    )
    require(count and summary and int(summary[1]) >= len(DESK_TESTS)
            and int(summary[1]) + int(summary[2]) == int(count[1]),
            "Missing or incomplete window test result; inspect desk.log and desk.err")
    for test in DESK_TESTS:
        require(f"test {test} ... ok" in lines, f"Missing passed desk test {test}; check the Cargo executable")
    return lines[-1]


def run(binary, output, kernel, user, system):
    check_binary(binary)
    path = search_path(Path(system["SystemRoot"]))
    log = output / "desk.log"
    with smoke.temporary_profile(prefix="run-", dir=output) as scratch:
        root = Path(scratch)
        local, profile, bin_dir = root / "local", root / "profile", root / "bin"
        for folder in (local, profile, bin_dir):
            folder.mkdir()
        exe = bin_dir / binary.name
        with binary.open("rb") as source, exe.open("xb") as target:
            shutil.copyfileobj(source, target)
        env = smoke.environment(profile, local, bin_dir, "kit", system)
        del env["HERDR_NATIVE_DEFER_PROBES"], env["HERDR_NATIVE_LANG"]
        env.update(PATH=path, LANG="en_US.UTF-8", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="NUL")
        # guard_neighbor inspects the profile on normal exit, after the job drains.
        failure = None
        with smoke.guard_neighbor(profile, env):
            with smoke.isolated_job(kernel, user, env["HC_SESSION"]) as (_, job, stack):
                proc, _ = smoke.launch(kernel, job, exe, profile, env, stack,
                                       args=("--test-threads=1", "--color=never"), stdout=log)
                try:
                    smoke.successful(kernel, proc, TIMEOUT_MS)
                except (RuntimeError, OSError) as error:
                    failure = error
        if failure is not None:
            raise failure
    return result(log.read_text(encoding="utf-8", errors="replace"))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--scratch", type=Path, required=True)
    args = parser.parse_args()
    require(os.name == "nt" and c.sizeof(c.c_void_p) == 8, "Requires 64-bit Windows Python")
    user = c.WinDLL("user32", use_last_error=True)
    kernel = c.WinDLL("kernel32", use_last_error=True)
    user.CreateDesktopW.restype = kernel.CreateJobObjectW.restype = w.HANDLE
    kernel.ResumeThread.restype = w.DWORD
    windows = c.create_unicode_buffer(32768)
    require(0 < kernel.GetSystemWindowsDirectoryW(windows, len(windows)) < len(windows),
            "Cannot locate Windows")
    system = dict(os.environ, SystemRoot=windows.value, WINDIR=windows.value,
                  COMSPEC=str(Path(windows.value) / "System32/cmd.exe"))
    output = new_run(args.scratch.absolute())
    print("Logs:", output, flush=True)
    print(run(args.binary.absolute(), output, kernel, user, system))


if __name__ == "__main__":
    main()
