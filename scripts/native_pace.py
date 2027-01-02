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

PARTS = 4  # of a run that are told apart, since most games get busier
CPU = ("eventWait", "events", "update", "acquire", "encode", "submit", "present", "after")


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
    yield {"traceFrames": 8192, "command": {"kind": "platform", "name": "resolution", "data": {"scale": args.scale}}}
    if args.passes:
        yield {"command": {"kind": "platform", "name": "measureGpu", "data": {"on": True}}}
    yield {"wait": args.after, "import": "run.recording.json",
           "command": {"kind": "platform", "name": "importRecording", "data": {"replay": True}}}
    yield {"wait": {"tick": tick}, "within": args.within, "inspect": "times.json"}
    yield {"trace": "frames.json"}
    yield {"exit": True}


def pictures(events):
    """The pictures of the run itself, without those of the menu before it: what took how many milliseconds.
    `{frame: {"tick":…, "ms":…, "cpu": {part: ms}, "card": ms or None, "unnamed": ms, "passes": {name: ms}}}`"""
    spans = [(event, event["args"]) for event in events if event.get("ph") == "X" and "frame" in event.get("args", {})]
    # Only the processor's spans know the tick. The card's know their picture.
    rows = {args["frame"]: {"tick": args["tick"], "ms": None, "cpu": {}, "card": None, "unnamed": 0, "passes": {}}
            for _, args in spans if args.get("tick")}
    for event, args in spans:
        row = rows.get(args["frame"])
        if row is None:
            continue
        ms, name = event["dur"] / 1000, event["name"]
        if name == "Frame":
            row["ms"] = ms
        elif name == "Device frame":
            row["card"], row["unnamed"] = ms, args.get("unnamedMs") or 0
        elif event.get("cat") == "gpu":
            row["passes"][name] = row["passes"].get(name, 0) + ms
        elif name in CPU:
            row["cpu"][name] = row["cpu"].get(name, 0) + ms
    return {frame: row for frame, row in rows.items() if row["ms"] is not None}


def summary(rows):
    """What these pictures took: the time between them, and the means of its parts."""
    rows = list(rows)
    times = sorted(row["ms"] for row in rows)
    at = lambda share: round(times[min(len(times) - 1, int(len(times) * share))], 2)
    timed = [row for row in rows if row["card"] is not None]

    def means(key, among):
        names = {name for row in among for name in row[key]}
        out = {name: round(sum(row[key].get(name, 0) for row in among) / len(among), 3) for name in names}
        return dict(sorted(((k, v) for k, v in out.items() if v >= .01), key=lambda row: -row[1]))

    return {"ticks": [min(row["tick"] for row in rows), max(row["tick"] for row in rows)], "pictures": len(rows),
            "p50": at(.5), "p95": at(.95), "processor": means("cpu", rows),
            "card": round(sum(row["card"] for row in timed) / len(timed), 2) if timed else None,
            "unnamed": round(sum(row["unnamed"] for row in timed) / len(timed), 2) if timed else None,
            "passes": means("passes", timed) if timed else {}}


def parts(rows):
    """The run in PARTS of as many ticks each, from first to last."""
    last = max(row["tick"] for row in rows.values()) + 1
    found = [[row for row in rows.values() if row["tick"] * PARTS // last == part] for part in range(PARTS)]
    return [summary(part) for part in found if part]


def triangles(graphics):
    """What the last picture drew: all triangles of its models in view and in the shadow maps of the sun, and
    the models with the most, `[name, in view, in shadow maps]`."""
    drawn = graphics.get("geometry", {}).get("visuals")
    if not drawn:
        return None
    return {"view": drawn.get("triangles", 0), "shadows": drawn.get("shadowTriangles", 0),
            "heaviest": [[row["model"], row["opaque"] + row["transparent"], sum(row["sun"])]
                         for row in drawn.get("heaviest", [])]}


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
    rows = pictures(json.loads((folder / "frames.json").read_text(encoding="utf-8"))["traceEvents"])
    if not rows:
        raise ValueError(f"{player} drew no picture of the run")
    graphics = json.loads(times.read_text(encoding="utf-8"))["metrics"]["graphics"]
    return {"size": graphics["internal"], **summary(rows.values()), "parts": parts(rows), "triangles": triangles(graphics)}


def text(name, row):
    lines = [f"{name}: {row['pictures']} pictures of {row['size'][0]}x{row['size'][1]}",
             f"  {'ticks':>11} {'p50':>7} {'p95':>7} {'card':>7}  processor"]
    for part in [*row["parts"], row]:
        ticks = f"{part['ticks'][0]}-{part['ticks'][1]}"
        card = "-" if part["card"] is None else f"{part['card']:.1f}"
        busy = ", ".join(f"{k} {v:.1f}" for k, v in part["processor"].items() if v >= .05)
        lines.append(f"  {ticks:>11} {part['p50']:7.1f} {part['p95']:7.1f} {card:>7}  {busy}")
    last = row["parts"][-1]
    if last["passes"]:
        lines.append(f"  the card in the last part, {last['unnamed']:.2f} ms of it without a name")
        lines += [f"  {ms:9.3f}  {what}" for what, ms in last["passes"].items()]
    if drawn := row.get("triangles"):
        lines.append(f"  triangles of the last picture: {drawn['view']:,} in view, {drawn['shadows']:,} in the sun's shadow maps")
        lines += [f"  {seen:11,} {cast:12,}  {model}" for model, seen, cast in drawn["heaviest"][:8]]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("pairs", nargs="+", metavar="PLAYER REPORT")
    parser.add_argument("--size", default="1920x1080", help="of the window")
    parser.add_argument("--scale", type=float, default=1.0, help="how much of the window's width is drawn, from 0.5")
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
