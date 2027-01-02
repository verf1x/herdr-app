"""Exercise the unpacked Kit window only on its own private Windows desktop."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import struct
import time

import windows_smoke as smoke
from windows_smoke import checked, require

CLIENT_SIZE = (1180, 780)
STEPS = [
    ("settings", 244, 760, None),
    ("themes", 740, 101, None),
    ("paper", 590, 242, "light"),
    ("stillglass", 456, 571, "dark"),
    ("moss", 442, 496, "dark"),
]


def package(path):
    require(path.name == "window.exe" and path.parent.name == "bin", "Expected unpacked bin/window.exe")
    return smoke.launch_paths(path, None, "kit")


def check_frame(data):
    require(data.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR") and len(data) > 24
            and struct.unpack_from(">II", data, 16) == CLIENT_SIZE, "Unexpected Kit screenshot or scale")


def verify_theme(settings, mode, name):
    require(settings.get("appearance") == mode and settings.get("theme", {}).get(mode) == name,
            f"Expected active {mode} theme {name}")


def click(owned, send, x, y):
    for message, flags in ((0x200, 0), (0x201, 1), (0x202, 0)):
        hwnd, width, height = owned()
        require(0 <= x < width and 0 <= y < height, "Outside the client area")
        send(hwnd, message, flags, x | (y << 16))


def exercise(app, root, env, out):
    user = c.WinDLL("user32", use_last_error=True)
    kernel = c.WinDLL("kernel32", use_last_error=True)
    user.CreateDesktopW.restype = kernel.CreateJobObjectW.restype = w.HANDLE
    kernel.ResumeThread.restype = w.DWORD
    with smoke.isolated_job(kernel, user, env["HC_SESSION"]) as (desktop, job, stack):
        def start():
            proc, pid = smoke.launch(kernel, job, app, root, env, stack)
            for _ in range(100):
                require(kernel.WaitForSingleObject(proc, 200) == 258, "Window exited")
                first = smoke.window_for(user, desktop, pid)
                if first:
                    return proc, pid, first
            raise RuntimeError("No visible Kit window")

        def owned():
            current = smoke.window_for(user, desktop, pid)
            smoke.verify_window(first, current, kernel.WaitForSingleObject(proc, 0) == 258)
            member, owner, rect = w.BOOL(), w.DWORD(), w.RECT()
            checked(kernel.IsProcessInJob(proc, job, c.byref(member)))
            hwnd = w.HWND(first[0])
            checked(user.GetWindowThreadProcessId(hwnd, c.byref(owner)))
            require(member.value and owner.value == pid, "Window outside the test job")
            checked(user.GetClientRect(hwnd, c.byref(rect)))
            return first[0], rect.right, rect.bottom

        def command(name, *args):
            owned()
            path = root / (name + ".log")
            client, _ = smoke.launch(kernel, job, app, root, env, stack,
                                     args=("--native", *args), stdout=path)
            smoke.successful(kernel, client, 35000)
            owned()
            return path

        def capture(name):
            time.sleep(.65)
            path = out / (name + ".png")
            command(name, "shot", str(path))
            check_frame(path.read_bytes())
            print(name, owned()[1:], flush=True)

        def target():
            window = owned()
            require(window[1:] == CLIENT_SIZE, "Unexpected fixture dimensions")
            return window

        def send(hwnd, msg, flags, coords):
            checked(user.PostMessageW(w.HWND(hwnd), msg, flags, coords))

        smoke.probe_core(kernel, job, root, env, stack)
        proc, pid, first = start()
        time.sleep(4)
        status = json.loads(command("status", "status").read_bytes())
        require(status["layout"] == "kit" and not status.get("errors"), "Wrong Kit window")
        smoke.wait_for_engine(Path(env["HERDR_NATIVE_HOME"]), Path(env["LOCALAPPDATA"]), owned)
        capture("initial")
        settings = Path(env["HERDR_APP_HOME"]) / "settings.json"
        for name, x, y, mode in STEPS:
            click(target, send, x, y)
            capture(name)
            if mode:
                verify_theme(json.loads(settings.read_bytes()), mode, name)
                print("Verified", mode, name)

        def close():
            checked(user.PostMessageW(w.HWND(owned()[0]), 0x10, 0, 0))
            smoke.successful(kernel, proc, 10000)

        close()
        proc, pid, first = start()
        time.sleep(4)
        state = json.loads(command("reopened-status", "status").read_bytes())
        require(state["layout"] == "kit" and not state.get("errors"), "Wrong reopened window")
        capture("reopened")
        verify_theme(json.loads(settings.read_bytes()), "dark", "moss")
        close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="bin/window.exe from a trusted unpacked format-2 candidate")
    args = parser.parse_args()
    require(os.name == "nt" and c.sizeof(c.c_void_p) == 8, "Requires 64-bit Windows")
    app, core = package(args.app)
    out = smoke.evidence_output(Path(__file__).resolve().parents[1] / ".evidence")
    print("Evidence:", out, flush=True)
    with smoke.temporary_profile(prefix="hn-") as tmp:
        local = Path(tmp).absolute()
        require(local.drive.lower() == Path(os.environ["SystemRoot"]).drive.lower(),
                "TEMP must point to a short path on the system drive")
        with smoke.temporary_profile(prefix="profile-", dir=out) as scratch:
            root = Path(scratch)
            env = smoke.environment(root, local, core, "kit", os.environ)
            with smoke.guard_neighbor(root, env):
                exercise(app, root, env, out)
    print("Normal exit, neighbor unchanged")


if __name__ == "__main__":
    main()
