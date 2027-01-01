"""Plays a recorded game on the screen in real time and says how long its pictures take.

`pe pace PLAYER REPORT [PLAYER REPORT ...]` calls it. PLAYER is an exported desktop player, REPORT what
`--report` or `record` wrote for a run of the same game. With several pairs they take turns, so that a
computer that gets warm or busy slows all of them alike. Nothing else should use the graphics card.
`--passes` also times every pass on the graphics card by its own name, which costs a little itself.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

LAST = 120  # pictures at the end of the run whose passes count


def program(path):
    """The file to start of a player, also for the app of a Mac."""
    path = Path(path).resolve(strict=True)
    if path.is_file():
        return path
    folder = path / "Contents/MacOS" if path.suffix == ".app" else path
    found = [p for p in sorted(folder.iterdir())
             if p.is_file() and (p.suffix == ".exe" or (p.suffix == "" and p.stat().st_mode & 0o111))]
    if len(found) != 1:
        raise ValueError(f"{path} holds {len(found)} programs. Name the file of the player")
    return found[0]


def steps(tick, args):
    """What the player does: take the recording, play it to its end, write down the times."""
    yield {"command": {"kind": "platform", "name": "resolution", "data": {"scale": args.scale}}}
    if args.passes:
        yield {"command": {"kind": "platform", "name": "measureGpu", "data": {"on": True}}}
    yield {"wait": args.after, "import": "run.recording.json",
           "command": {"kind": "platform", "name": "importRecording", "data": {"replay": True}}}
    yield {"wait": {"tick": tick}, "within": args.within, "inspect": "times.json"}
    if args.passes:
        yield {"trace": "frames.json"}
    yield {"exit": True}


def by_pass(events):
    """Milliseconds a picture of each named pass, and of the whole card, over the last pictures of the run."""
    spans, rows = [], {}
    for event in events:
        frame = event.get("args", {}).get("frame")
        if event.get("ph") != "X" or (event.get("cat") != "gpu" and event.get("tid") != 2):
            continue
        if event["name"] == "Device frame":
            spans.append((frame, event["dur"] / 1000, event["args"].get("unnamedMs", 0)))
        else:
            row = rows.setdefault(event["name"], {})
            row[frame] = row.get(frame, 0) + event["dur"] / 1000
    spans = spans[-LAST:]
    if not spans:
        raise ValueError("the card of this computer times no passes")
    kept = {frame for frame, _, _ in spans}
    mean = lambda values: round(sum(values) / len(spans), 3)
    named = {name: mean([ms for frame, ms in row.items() if frame in kept]) for name, row in rows.items()}
    return {"frames": len(spans), "ms": mean([s[1] for s in spans]), "unnamed": mean([s[2] for s in spans]),
            "passes": dict(sorted(((k, v) for k, v in named.items() if v >= .01), key=lambda row: -row[1]))}


def play(player, report, folder, args):
    """The times of one run."""
    run = json.loads(Path(report).read_text(encoding="utf-8"))
    recording = run.get("recording", run)
    tick = args.tick or run.get("tick") or recording.get("ticks")
    if not tick:
        raise ValueError(f"{report} does not say how long it is. Give its last tick with --tick")
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "run.recording.json").write_text(json.dumps(recording), encoding="utf-8")
    (folder / "take.json").write_text(json.dumps(list(steps(max(1, tick - 2), args))), encoding="utf-8")
    done = subprocess.run(
        [str(player), "--script", str(folder / "take.json"), "--script-hidden", "--data", str(folder / "data"),
         "--profile", args.profile, "--size", args.size, "--audio", "null"],
        capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=args.within + 300)
    times = folder / "times.json"
    if not times.is_file():
        raise ValueError(f"{player} did not reach tick {tick}:\n{(done.stdout + done.stderr)[-1200:]}")
    metrics = json.loads(times.read_text(encoding="utf-8"))["metrics"]
    frame, card = metrics["frameTime"], metrics["frameTime"]["gpu"]
    part = lambda rows, n: {k: round(v / n, 2) for k, v in sorted(rows.items(), key=lambda row: -float(row[1] or 0))
                            if isinstance(v, (int, float)) and v / n >= .05}
    out = {"frames": frame["frames"], "p50": metrics["frameMs"]["p50"], "p95": metrics["frameMs"]["p95"],
           "processor": part(frame["partsMs"], max(1, frame["frames"])),
           "card": {"ms": round(card["spanMs"] / max(1, card["frames"]), 2), **part(card["partsMs"], max(1, card["frames"]))},
           "size": metrics["graphics"]["internal"]}
    if args.passes:
        out["byPass"] = by_pass(json.loads((folder / "frames.json").read_text(encoding="utf-8"))["traceEvents"])
    return out


def text(name, row):
    parts = lambda rows: ", ".join(f"{k} {v}" for k, v in rows.items() if k != "ms")
    lines = [f"{name}: {row['p50']:.1f} ms a picture, {row['p95']:.1f} at the 95th percentile, {row['frames']} pictures of {row['size']}",
             f"  processor: {parts(row['processor'])}", f"  card {row['card']['ms']}: {parts(row['card'])}"]
    if "byPass" in row:
        by = row["byPass"]
        lines.append(f"  the last {by['frames']} pictures: {by['ms']} on the card, {by['unnamed']} of it without a name")
        lines += [f"  {ms:9.3f}  {what}" for what, ms in by["passes"].items()]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("pairs", nargs="+", metavar="PLAYER REPORT")
    parser.add_argument("--size", default="1920x1080", help="of the window")
    parser.add_argument("--scale", type=float, default=1.0, help="how much of the window's width is drawn")
    parser.add_argument("--profile", default="high")
    parser.add_argument("--turns", type=int, default=2, help="how often each of them plays")
    parser.add_argument("--passes", action="store_true")
    parser.add_argument("--tick", type=int, help="the last one to play. Without it the whole run")
    parser.add_argument("--after", type=json.loads, default={"frames": 4}, metavar="JSON",
                        help='what to wait for before the run starts, such as {"phase":"menu"}')
    parser.add_argument("--within", type=int, default=900, help="seconds for one run")
    parser.add_argument("--out", type=Path, help="keeps the files of the runs")
    parser.add_argument("--json", action="store_true", help="print one JSON value")
    args = parser.parse_args()
    if len(args.pairs) % 2:
        parser.error("give a report for every player")
    pairs = [(program(args.pairs[i]), args.pairs[i + 1]) for i in range(0, len(args.pairs), 2)]
    with tempfile.TemporaryDirectory(prefix="pe-pace-") as own:
        rows = []
        for turn in range(args.turns):
            for i, (player, report) in enumerate(pairs):
                name = f"{i + 1}.{turn + 1}"
                row = play(player, report, (args.out or Path(own)).resolve() / name, args)
                rows.append({"player": str(player), "turn": turn + 1, **row})
                if not args.json:
                    print(text(f"{name} {player.name}", row), flush=True)
        if args.json:
            print(json.dumps(rows))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        sys.exit(f"{type(error).__name__}: {error}" if isinstance(error, KeyError) else str(error))
