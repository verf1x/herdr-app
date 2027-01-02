"""Inside the private container started by scripts/test-native-window."""
from collections import Counter
import contextlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess as sp
import sys
import tempfile
import time

import film


BIN = Path("/native")
SHOTS = Path("/shots")
SCREEN = f"{film.WIDTH}x{film.HEIGHT}"
# Kit's feed uses Paper's background and Graphite's chrome.
APPEARANCES = {
    "light": ("paper", (255, 255, 255)),
    "dark": ("graphite", (16, 17, 20)),
}


def write_appearance(profile, appearance):
    palette, _ = APPEARANCES[appearance]
    with (profile / "settings.json").open("x") as settings:
        json.dump({"appearance": appearance, "theme": palette}, settings)


def check_appearance(appearance, pixels):
    palette, expected = APPEARANCES[appearance]
    colors = Counter(zip(pixels[::3], pixels[1::3], pixels[2::3]))
    if not colors:
        raise RuntimeError("empty startup screenshot sample")
    color, count = colors.most_common(1)[0]
    actual = "#" + bytes(color).hex()
    if count * 2 <= len(pixels) // 3 or any(abs(a - b) > 1 for a, b in zip(color, expected)):
        raise RuntimeError(f"{appearance}: expected the {palette} feed background, measured {actual}")
    return actual


def desktop_command():
    return [BIN / "herdr-app", "--native"]


def desktop_window():
    found = sp.run(["xdotool", "search", "--onlyvisible", "--name", "^Herdr Desktop$"],
                   capture_output=True, text=True, timeout=3).stdout.split()
    return found[0] if len(found) == 1 else None


def private_display(display, tmp=Path("/tmp"), proc=Path("/proc")):
    if not re.fullmatch(r":[0-9]+", display) or (tmp / ".X11-unix").is_symlink():
        return False
    try:
        pid = (tmp / f".X{display[1:]}-lock").read_text().strip()
        if not re.fullmatch(r"[1-9][0-9]*", pid):
            return False
        command = (proc / pid / "cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    return (os.path.basename(command[0]) == b"Xvfb" and os.fsencode(display) in command[1:]
            and any(command[i:i + 2] == [b"-nolisten", b"tcp"] for i in range(1, len(command))))


def wait_for(what, ready, seconds=12):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = ready()
        if result:
            return result
        time.sleep(.04)
    raise RuntimeError(f"timed out waiting for {what}")


def x(*args):
    sp.run(["xdotool", *map(str, args)], check=True, timeout=30)


def grab(*args):
    return ["ffmpeg", "-v", "error", "-filter_threads", "1", "-threads", "1",
            "-copyts", "-f", "x11grab", "-framerate", "60", "-video_size", SCREEN,
            "-probesize", "32", "-analyzeduration", "0", "-i", os.environ["DISPLAY"], *args]


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except sp.TimeoutExpired:
            process.kill()
            process.wait()


class Window:
    def __init__(self, tmp, theme):
        self.home = Path(tmp) / "bench"
        self.theme = theme
        self.out = SHOTS / theme
        self.out.mkdir()
        self.kept = self.home / "state/window.json"
        self.log = Path(tmp) / "window.log"
        self.env = dict(os.environ, HOME=str(self.home / "home"), SHELL="/bin/sh",
                        XDG_RUNTIME_DIR=tmp, HERDR_APP_HOME=str(self.home / "profile"),
                        HC_SESSION="test-" + Path(tmp).name, HERDR_NATIVE_HOME=str(self.home / "state"),
                        STAND_IN_HOME=str(self.home / "agent"),
                        HERDR_NATIVE_PREVIEW=str(BIN / "examples/stand-in"), HERDR_NATIVE_PERF="1",
                        HERDR_APP_NO_SOUND="1", HERDR_TELEMETRY="0", HERDR_APP_NO_UPDATE="1")
        self.env["HERDR_CORE_SESSION"] = self.env["HC_SESSION"]
        if (BIN / "core/hc").is_file():
            self.env["HERDR_CORE_DIRS"] = str(BIN / "core")
            self.env["PATH"] = str(BIN / "core") + os.pathsep + self.env["PATH"]
        seed = json.loads(sp.check_output([BIN / "examples/seed", self.home], env=self.env, timeout=40))
        write_appearance(self.home / "profile", theme)
        self.chat = seed["chat"]
        self.project = Path(seed["project"])
        if "--speed" in sys.argv:
            readme = self.project / "README.md"
            readme.write_text("Order 1999\n\n" + readme.read_text())
            with readme.open("a") as notes:
                for n in range(2000):
                    notes.write(f"\n## Order {n}\n\nTwo discounts apply to cart {n}.\n")
        sample = {k: seed[k] for k in ("projects", "sessions", "items")}
        if sample != dict(projects=20, sessions=1000, items=4000) or self.state().get("open") != self.chat:
            raise RuntimeError(f"unexpected seed: {sample}")
        self.report = dict(theme=theme, sample=sample, machine=platform.machine(),
                           kernel=platform.release(), screen=SCREEN, clips={},
                           cpu_quota=Path("/sys/fs/cgroup/cpu.max").read_text().strip()
                           if Path("/sys/fs/cgroup/cpu.max").exists() else None,
                           engine=sp.check_output([BIN / "herdr-native-engine", "--version"], env=self.env,
                                                  text=True).strip())

    def state(self):
        return json.loads(self.kept.read_text())

    def check(self):
        if self.engine.poll() is not None or self.window.poll() is not None:
            raise RuntimeError("engine or window exited")

    @contextlib.contextmanager
    def open(self):
        def target():
            self.check()
            return desktop_window()

        engine = BIN / "herdr-native-engine"
        with self.log.open("wb") as log, contextlib.ExitStack() as tasks:
            def start(*args):
                proc = sp.Popen(args, cwd=self.home, env=self.env, stdout=log, stderr=log)
                tasks.callback(stop, proc)
                return proc

            self.engine = start(engine, "engine")
            try:
                wait_for("the private engine", (self.home / "state/run/engine").exists)
                self.window = start(*desktop_command())
                win = wait_for("the GPUI window", target, 25)
                x("windowmove", win, 0, 0, "windowsize", win, film.WIDTH, film.HEIGHT, "windowfocus", win)
                time.sleep(1.2)
                self.check()
                yield self
                self.check()
            except Exception:
                print(self.log.read_text(errors="replace")[-2000:], file=sys.stderr)
                raise
            finally:
                if hasattr(self, "window"):
                    stop(self.window)
                if self.engine.poll() is None:
                    sp.run([engine, "stop"], env=self.env, check=True, timeout=12)
                    self.engine.wait(timeout=15)

    def shot(self, name):
        if not re.fullmatch(r"[a-zA-Z0-9_-]+", name):
            raise ValueError("use a short screenshot name")
        sp.run(grab("-nostdin", "-frames:v", "1", "-threads", "1", "-update", "1",
                    self.out / f"{name}.png"), check=True, timeout=15)

    def steps(self, commands):
        for command in commands:
            self.check()
            match command:
                case ["move", int(px), int(py)]:
                    x("mousemove", px, py)
                case ["click", int(px), int(py)]:
                    x("mousemove", px, py, "click", 1)
                case ["wheel", 4 | 5 as button, int(n)] if 0 < n <= 200:
                    x("click", "--repeat", n, "--delay", 55, button)
                case ["key", str(key)] if re.fullmatch(r"[A-Za-z0-9_+]+", key):
                    x("key", "--clearmodifiers", key)
                case ["type", str(words)] if len(words) < 250:
                    x("type", "--delay", 25, "--", words)
                case ["wait", int(ms)] if 0 <= ms <= 10000:
                    time.sleep(ms / 1000)
                case ["shot", str(name)]:
                    self.shot(name)
                case _:
                    raise ValueError(f"bad step: {command}")

    def record(self, name, commands):
        path = self.out / f"{name}.mkv"
        progress = self.home / (name + ".progress")
        cmd = grab("-progress", progress, "-stats_period", "0.1", "-c:v", "ffv1", "-pix_fmt", "gray",
                   "-threads", "1", "-enc_time_base", "1:1000", "-fps_mode", "passthrough",
                   "-avoid_negative_ts", "disabled", path)
        with sp.Popen(cmd, stdin=sp.PIPE) as recorder:
            try:
                wait_for("the first captured frame",
                         lambda: progress.exists() and "frame=" in progress.read_text())
                time.sleep(.2)
                pressed = time.time_ns() // 1_000_000
                self.steps(commands)
                path.with_suffix(".ms").write_text(str(pressed))
                time.sleep(.65)
                recorder.communicate(b"q\n", timeout=10)
                if recorder.returncode:
                    raise RuntimeError(f"capture exited with {recorder.returncode}")
            finally:
                stop(recorder)
        report = film.read(path, prove=name == "scroll")
        self.report["clips"][name] = report
        print(f"{self.theme}/{name}: {report['changes']} changes, first {report['first_ms']} ms, "
              f"max sample gap {report['sample_gap_ms']} ms, issues {report['issues']}")

    def exercise(self):
        self.shot("start")
        # Sample the captured feed, excluding the title bar and composer.
        left, right = film.PANES["feed"]
        width, height = right - left, film.BOTTOM - film.TOP
        pixels = sp.check_output([
            "ffmpeg", "-v", "error", "-i", self.out / "start.png",
            "-vf", f"crop={width}:{height}:{left}:{film.TOP}", "-frames:v", "1",
            "-threads", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-",
        ], timeout=15)
        if len(pixels) != width * height * 3:
            raise RuntimeError("incomplete startup screenshot sample")
        background = check_appearance(self.theme, pixels)
        self.report["start_background"] = background
        print(f"{self.theme}: startup feed background {background}", flush=True)
        x("mousemove", 710, 393)
        self.record("scroll", [["wheel", 4, 12]])
        self.shot("reading")
        self.record("switch", [["key", "ctrl+Tab"]])
        wait_for("another thread", lambda: self.state().get("open") not in (None, self.chat))
        self.shot("next")
        self.steps([["key", "ctrl+shift+Tab"]])
        wait_for("the long thread", lambda: self.state().get("open") == self.chat)
        if "--speed" in sys.argv:
            from speed import measure
            self.report["samples"] = measure(self)
        if (SHOTS / "steps.json").exists():
            self.steps(json.loads((SHOTS / "steps.json").read_text()))
        (SHOTS / f"{self.theme}.json").write_text(json.dumps(self.report, indent=2) + "\n")
        clips = self.report["clips"]
        return all(film.passes_check(clips[action], action) for action in ("scroll", "switch"))


def main():
    if not Path("/.dockerenv").exists() or not private_display(os.environ.get("DISPLAY", "")):
        raise SystemExit("use scripts/test-native-window with its private Xvfb")
    ok = True
    for theme in sys.argv[1:]:
        if theme in ("light", "dark"):
            with tempfile.TemporaryDirectory(prefix="window-") as tmp, Window(tmp, theme).open() as window:
                ok = window.exercise() and ok
    if not ok:
        raise SystemExit("transition failed: inspect the reports and clips")


if __name__ == "__main__":
    main()
