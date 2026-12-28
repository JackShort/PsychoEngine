"""Compare native pass measurements with a Chrome trace of the same scripted window."""
import argparse
import collections
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
PLAYER = ROOT / "target/native" / ("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player")


def check(data, trace):
    timeline = data["metrics"]["frameTime"]
    assert timeline["frames"] >= 48, timeline
    assert timeline["frames"] == data["metrics"]["frames"], data["metrics"]
    assert abs(timeline["unexplainedMs"]) < .01, timeline
    for name in ("events", "update", "encode", "after", "script"):
        assert timeline["partsMs"][name] is not None, timeline
    gpu = timeline["gpu"]
    assert gpu and gpu["frames"] > 2, timeline
    assert gpu["timed"] in ("allWork", "timedPasses"), gpu
    assert all(math.isfinite(v) and v >= 0 for v in gpu["partsMs"].values()), gpu
    assert {"forward", "transfer"} <= gpu["partsMs"].keys(), gpu
    total = sum(gpu["partsMs"].values()) + gpu["unnamedMs"] - gpu["aheadMs"]
    assert abs(total - gpu["spanMs"]) < .05, gpu

    assert trace["metadata"]["timeUnit"] == "us"
    assert 0 < trace["metadata"]["lateAcquires"] < timeline["frames"], trace["metadata"]
    spans = [e for e in trace["traceEvents"] if e["ph"] == "X"]
    assert all(e["dur"] >= 0 for e in spans)
    cpu = [e for e in spans if e["pid"] == 1 and e["name"] == "Frame"]
    assert len(cpu) == timeline["frames"]
    assert all("tick" in e["args"] for e in cpu)
    by_frame = collections.defaultdict(list)
    for e in spans:
        if e["pid"] == 2:
            by_frame[e["args"]["frame"]].append(e)
    frames = []
    repeats = 0
    names = collections.Counter()
    for events in by_frame.values():
        device, *parts = events
        assert device["name"] == "Device frame" and parts, events
        if device["args"]["timed"] != gpu["timed"]:
            continue
        frames.append(device)
        last = None
        seen = set()
        for p in parts:
            assert last is None or last <= p["ts"], events
            last = p["ts"] + p["dur"]
            if p["ts"] >= device["ts"]:
                assert last <= device["ts"] + device["dur"], events
            if p["name"] in seen:
                repeats += 1
            seen.add(p["name"])
            names[p["name"]] += p["dur"]
    assert len(frames) == gpu["frames"], (len(frames), gpu)
    assert names.keys() == gpu["partsMs"].keys(), (names, gpu)
    # The trace floors both endpoints to microseconds. Per-frame totals use
    # unrounded times, so the error is bounded by one us per span.
    for name, us in names.items():
        occurrences = sum(1 for e in spans if e["pid"] == 2 and e["name"] == name)
        assert abs(us - 1000 * gpu["partsMs"][name]) <= occurrences + 2, (name, us, gpu)
    return dict(frames=len(cpu), measured=len(frames), lateAcquires=trace["metadata"]["lateAcquires"], repeatedDraws=repeats, gpu=gpu)


def run(player, project, out):
    work = out.resolve()
    work.mkdir(parents=True, exist_ok=True)
    game = work / "game"
    shutil.copytree(project, game, ignore=shutil.ignore_patterns(".engine"))
    script = work / "script.json"
    script.write_text(json.dumps([
        {"traceFrames": 2048},
        {"wait": {"frames": 5}},
        {"command": {"kind": "platform", "name": "measureGpu", "data": {"on": True}}},
        {"wait": {"frames": 48}},
        {"inspect": "frames.json", "trace": "trace.json"},
        {"exit": True},
    ]))
    proc = subprocess.run([str(player.resolve()), str(game), "--data", str(work / "data"),
                           "--size", "640x360", "--audio", "null", "--script", str(script)],
                          text=True, capture_output=True, timeout=240, cwd=work)
    if proc.returncode:
        raise RuntimeError(f"player exited with {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
    return check(json.loads((work / "frames.json").read_bytes()),
                 json.loads((work / "trace.json").read_bytes()))


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--player", type=Path, default=Path(os.environ.get("DESKTOP_PLAYER", PLAYER)))
    ap.add_argument("--project", type=Path, default=ROOT / "tests/fixtures/first-game")
    ap.add_argument("--out", type=Path, help="Keep the script, game copy, inspection and trace in a new directory")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="desktop-trace-") as folder:
        print(json.dumps(run(args.player, args.project, args.out or Path(folder)), sort_keys=True))
