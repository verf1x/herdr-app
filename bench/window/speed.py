"""Sample the window and engine exactly between two GPUI meter reports."""
from collections import Counter
import ctypes
import json
import os
from pathlib import Path
import subprocess
import stat
import struct
import time


def snapshot(window):
    """No other desktop runs in this container. Omit the recorder and raster tests."""
    result = {}
    for folder in Path("/proc").glob("[0-9]*"):
        pid = int(folder.name)
        try:
            cmd = (folder / "cmdline").read_bytes().split(b"\0")
            if pid == window.window.pid:
                kind = "window"
            elif pid == window.engine.pid:
                kind = "engine"
            elif cmd[:2] == [b"/native/herdr-native-engine", b"host"]:
                kind = "hosts"
            elif cmd[0].startswith(os.fsencode(window.home / "home/.local/bin") + b"/"):
                kind = "agents"
            else:
                continue
            fields = (folder / "stat").read_text().rsplit(")", 1)[1].split()
            # Fields 14, 15 and 22. PID reuse during a sample is possible.
            ticks = int(fields[11]) + int(fields[12])
            pss = next(int(line.split()[1]) for line in (folder / "smaps_rollup").read_text().splitlines()
                       if line.startswith("Pss:"))
            result[pid, fields[19]] = (kind, ticks, pss)
        except (FileNotFoundError, ProcessLookupError):
            continue
    return result


def exited(before, after):
    """Observed exits only. A process entirely between snapshots is invisible."""
    return dict(Counter(before[key][0] for key in before.keys() - after.keys()))


def usage(before, after, duration):
    """CPU of processes still alive at the end, not the entire process tree."""
    rate = os.sysconf("SC_CLK_TCK")
    totals = {}
    for identity, (kind, ticks, pss) in after.items():
        seconds = (ticks - before.get(identity, (None, 0, 0))[1]) / rate
        part = totals.setdefault(kind, dict(processes=0, pss_kib=0, cpu_percent=0))
        part["processes"] += 1
        part["pss_kib"] += pss
        part["cpu_percent"] += round(100 * seconds / duration, 2)
    if not {"window", "engine"} <= totals.keys():
        raise RuntimeError("window or engine missing from sample")
    return totals


def storage(root):
    # A journal can reserve a large sparse file before writing a single page.
    # Count blocks separately and tolerate temporary files vanishing mid-walk.
    logical, allocated, files = 0, 0, set()
    for path in root.rglob("*"):
        try:
            info = path.lstat()
        except FileNotFoundError:
            continue
        # kit, open and the editor commands all point to the engine binary
        # outside this state directory. Count neither their target nor aliases.
        identity = info.st_dev, info.st_ino
        if stat.S_ISREG(info.st_mode) and identity not in files:
            files.add(identity)
            logical += info.st_size
            allocated += info.st_blocks * 512
    return dict(logical_bytes=logical, allocated_bytes=allocated)


def ocr(path):
    result = subprocess.run(
        ["tesseract", str(path), "stdout", "--psm", "6"],
        check=True, capture_output=True, text=True, timeout=10,
    )
    return result.stdout.lower()


def has_readme_marker(text):
    return "order 1999" in text


def document(window, name, path):
    opened = f"{name}-opened"
    window.steps([["move", 1250, 530], ["key", "ctrl+Home"], ["wait", 120],
                  ["shot", f"{opened}-baseline"], ["key", "ctrl+shift+o"], ["wait", 220],
                  ["type", path], ["wait", 280]])

    # window.json records only the panel. Watch the file itself, after the
    # picker has searched, and stop before scrolling or opening another file.
    libc = ctypes.CDLL(None, use_errno=True)
    in_open, in_access = 0x20, 0x01
    fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        watch = libc.inotify_add_watch(fd, os.fsencode(window.project / path), in_open | in_access)
        if watch < 0:
            raise OSError(ctypes.get_errno(), "inotify_add_watch", path)
        window.steps([["key", "Return"], ["wait", 500], ["shot", opened]])
        try:
            events = os.read(fd, 65536)
        except BlockingIOError:
            events = b""
    finally:
        os.close(fd)

    # A single file watch has no trailing names in its inotify_event records.
    seen_open = False
    for wd, mask, _, _ in struct.iter_unpack("iIII", events):
        if wd == watch:
            if seen_open and mask & in_access:
                break
            if mask & in_open:
                seen_open = True
    else:
        raise RuntimeError(f"{name}: no open and read of {path} after Return")
    if (window.out / f"{opened}.png").read_bytes() == (window.out / f"{opened}-baseline.png").read_bytes():
        raise RuntimeError(f"{name}: opening {path} did not change the visible file")
    window.steps([["move", 1250, 530], ["wheel", 5, 48]])


def measure(window):
    # The window's tick is measured by the window, not by the input script.
    # Start on a fresh tick so the earlier film playback is not charged to it.
    with window.log.open("r", errors="replace") as log:
        log.seek(0, 2)

        def period():
            until = time.monotonic() + 10
            while time.monotonic() < until:
                window.check()
                line = log.readline()
                if line.startswith("native-perf "):
                    return json.loads(line.removeprefix("native-perf "))
                if not line:
                    time.sleep(.015)
            raise RuntimeError("missing HERDR_NATIVE_PERF=1 reports")

        samples = {}
        period()

        def run(name, steps=(), component=None, tab=None, path=None):
            window.check()
            before = snapshot(window)
            began = time.monotonic()
            if path:
                document(window, name, path)
                component = tab = "files"
            else:
                window.steps(steps)
            report = period()
            seconds = time.monotonic() - began
            after = snapshot(window)
            if abs(seconds * 1000 - report["elapsed_ms"]) > 400:
                raise RuntimeError(f"{name}: workload did not fit the sampling period")
            system = usage(before, after, seconds)
            frame = report["parts"]["window"]
            if name != "rest" and frame["count"] < 12:
                raise RuntimeError(f"{name}: no visible work")
            if component and not report["parts"].get(component, {}).get("count"):
                raise RuntimeError(f"{name}: the window did not exercise {component}")
            if name == "streaming" and not {"agents", "hosts"} <= system.keys():
                raise RuntimeError("the stand-in did not start")
            state = window.state()
            if state.get("open") != window.chat or state.get("panel", {}).get("tab") != tab:
                raise RuntimeError(f"{name}: wrong thread or panel")
            if path:
                report["read_after_return"] = path
            report.update(processes=system, exited_since_start=exited(before, after),
                          cpu_scope="present_at_end", storage=storage(window.home / "state"))
            samples[name] = report
            print(f"{window.theme}/{name}: {frame['count']} frames, {frame['avg_ms']:.2f} ms avg, "
                  f"{frame['max_ms']:.2f} ms max, {report['stall_ms']:.2f} ms stall, "
                  f"window {system['window']['cpu_percent']:.1f}%, engine {system['engine']['cpu_percent']:.1f}%")

        run("rest", [])
        run("switching", [["key", "ctrl+Tab"], ["wait", 210],
                          ["key", "ctrl+shift+Tab"], ["wait", 210]] * 8, "sidebar")
        run("search", [["key", "ctrl+shift+k"], ["wait", 300], ["type", "discount 009"],
                       ["wait", 600], ["move", 700, 400], ["wheel", 5, 15], ["key", "Escape"]], "search")
        run("scrolling", [["move", 700, 400], ["wheel", 4, 68]], "feed")
        run("typing", [["click", 621, 812], ["type", "count 500 every 8 in paragraphs "
                       "Check the subtotal for every cart containing two discounts and one paper coupon."]], "composer")
        run("streaming", [["key", "Return"]], "updates")

        run("source", path="src/cart.rs")
        run("markdown", path="README.md")
        run("changes", [["click", 1178, 24], ["wait", 650], ["click", 963, 159],
                        ["wait", 420], ["move", 1250, 560], ["wheel", 5, 52]], "changes", "changes")
        window.shot("changes")
        if not has_readme_marker(ocr(window.out / "markdown-opened.png")):
            raise RuntimeError("markdown: README content was not visible")
        return samples
