"""Read the bench's 60 Hz lossless clips, with the time of input on the same clock."""
import argparse
import collections
import json
from pathlib import Path
import subprocess
import zlib

WIDTH, HEIGHT = 1440, 900
# Avoid title bars, the composer and the edges of the scroll views.
PANES = {"list": (18, 245), "feed": (408, 970), "right": (1100, 1410)}
TOP, BOTTOM = 85, 692


def rows(pixels, left, right):
    """Fingerprint text rows. Flat fills would outvote everything that moves."""
    out = []
    for y in range(TOP, BOTTOM):
        row = pixels[y * WIDTH + left:y * WIDTH + right]
        # Ignore isolated pixels, e.g. a scrollbar or a blinking caret.
        marks = len(row) - row.count(row[:1])
        out.append(zlib.crc32(row) if marks > 6 else 0)
    return out


def scroll(old, new):
    # A row which occurs twice might be two adjacent lines of a code block.
    # Only use unambiguous anchors, sampled at the original pixel resolution.
    def anchors(lines):
        counts = collections.Counter(lines)
        return {row: y for y, row in enumerate(lines) if row and counts[row] == 1}

    before, after = anchors(old), anchors(new)
    votes = collections.Counter(after[k] - before[k] for k in before.keys() & after.keys())
    if not votes:
        return 0
    delta, support = votes.most_common(1)[0]
    return delta if support >= max(18, sum(votes.values()) * .45) else 0


def inspect(times, frames, areas=PANES):
    """Times are milliseconds relative to the triggering key or mouse press."""
    if len(times) < 3 or times != sorted(times) or not times[0] < 0 < times[-1]:
        raise ValueError("the clip must span the input and contain a baseline")
    first = next(i for i, t in enumerate(times) if t >= 0)
    changes, motion, issues = [], [], []
    feed_changes = 0
    for pane in areas:
        series = frames[pane]
        if len(series) != len(times):
            raise ValueError("incomplete clip")
        activity = [sum(bool(x) for x in lines) for lines in series]
        last = {}
        for i in range(first, len(times)):
            old, now = series[i - 1], series[i]
            if old == now:
                continue
            t = times[i]
            changed = [y for y, (a, b) in enumerate(zip(old, now)) if a != b]
            if len(changed) >= 5:
                changes.append(t)
            if pane == "feed" and len(changed) >= 24:
                feed_changes += 1
                dy = scroll(old, now)
                if dy:
                    if motion and motion[-1]["dy"] * dy < 0 and t - motion[-1]["ms"] <= 250:
                        issues.append(dict(kind="JERK", pane=pane, frame=i, ms=t, dy=dy))
                    motion.append(dict(ms=t, dy=dy))
            # Only a transient loss counts. Navigating away may legitimately
            # replace an entire occupied pane by an empty one.
            if len(changed) < 30:
                continue
            for j in range(i + 1, len(times)):
                if times[j] - t > 200:
                    break
                occupied = min(activity[i - 1], activity[j])
                if occupied >= 32 and activity[i] < occupied * .35:
                    kind = "BLINK"
                elif times[j] - t <= 120 and sum(series[j][y] == old[y] for y in changed) >= max(30, .65 * len(changed)):
                    kind = "FLASH"
                else:
                    continue
                if t - last.get(kind, -1000) > 200:
                    issues.append(dict(kind=kind, pane=pane, frame=i, ms=t))
                    last[kind] = t
                break
    steps = sorted(set(changes))
    gaps = [b - a for a, b in zip(steps, steps[1:])]
    return dict(samples=len(times), changes=len(steps), first_ms=steps[0] if steps else None,
                last_ms=steps[-1] if steps else None, longest_gap_ms=max(gaps, default=0),
                sample_gap_ms=max(b - a for a, b in zip(times, times[1:])),
                motion=motion, feed_changes=feed_changes, issues=issues)


def check_regressions(times, frames):
    """Deliberately corrupt one reading, without altering the clip on disk."""
    at = next(i for i, t in enumerate(times) if t >= 0)
    base = frames["feed"][at - 1]
    lost = [0] * len(base)
    swapped = [row ^ 1 if row else 0 for row in base]
    shifted = base[30:] + lost[:30]
    for kind, variant in [("BLINK", lost), ("FLASH", swapped), ("JERK", shifted)]:
        result = inspect([-17, 0, 17], {"feed": [base, variant, base]}, ["feed"])
        if not any(issue["kind"] == kind for issue in result["issues"]):
            raise RuntimeError(f"the recording cannot demonstrate {kind}")


def read(path, prove=False):
    press = int(path.with_suffix(".ms").read_text())
    stamps = subprocess.check_output(["ffprobe", "-v", "error", "-show_entries",
                                      "packet=pts_time", "-of", "csv=p=0", path], text=True)
    times = [round(float(t) * 1000) - press for t in stamps.splitlines()]
    frames = {name: [] for name in PANES}
    # Packet timestamps were read above. Decode every packet once, even
    # when two X11 frames landed in the same nominal 1/60 s interval.
    cmd = ["ffmpeg", "-v", "error", "-threads", "1", "-filter_threads", "1", "-i", path,
           "-threads", "1", "-vf", "setpts=N/(60*TB)",
           "-enc_time_base", "1:1000", "-fps_mode", "passthrough",
           "-pix_fmt", "gray", "-f", "rawvideo", "-"]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as source:
        for _ in times:
            pixels = source.stdout.read(WIDTH * HEIGHT)
            if len(pixels) != WIDTH * HEIGHT:
                raise ValueError("short frame")
            for name, (left, right) in PANES.items():
                frames[name].append(rows(pixels, left, right))
        if source.stdout.read(1) or source.wait():
            raise ValueError("wrong number of frames")
    result = inspect(times, frames)
    if times[0] > -50 or times[-1] < 300 or len(times) < (times[-1] - times[0]) * .05:
        raise ValueError("recording too short or sampled below 50 Hz")
    if prove:
        check_regressions(times, frames)
    return result


def passes_check(result, action="scroll"):
    # Replacing a conversation changes the feed without necessarily moving rows.
    evidence = result["feed_changes"] if action == "switch" else result["motion"]
    return bool(evidence) and bool(result["changes"]) and not result["issues"]


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("clip", type=Path)
    cli.add_argument("--check", action="store_true")
    cli.add_argument("--prove", action="store_true", help="also check a blank, substitution and reversal")
    args = cli.parse_args()
    result = read(args.clip, prove=args.prove)
    print(json.dumps(result, indent=2))
    if args.check and not passes_check(result, args.clip.stem):
        raise SystemExit(1)
