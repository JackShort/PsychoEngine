"""Time an exported character stage on the desktop player.

`tests/character_stage.py --export --export-view NAME...` seals one build
per named view with the camera held there. This plays each of them in the
desktop player, lets the frame times settle, and writes what the player
reports: frame intervals, GPU time, internal resolution, memory, the
adapter, and whether the skin pass and the hair strands drew.

    python3 -B tests/character_desktop.py target/skinhair/party \
        --player target/native/psychoengine-player [--label after] \
        [--size 1280x720] [--frames 900] [--scale 1] [--repeat 3] [--profile compact]

The player sizes its frame to the GPU time it measures, so two builds can
settle at different resolutions. `--scale` holds the resolution at that share
of the window, which is what makes two runs comparable. `--repeat` plays each
view that many times and keeps the run with the median GPU time.
"""
import argparse
import json
import subprocess
import tempfile
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("stage", type=Path, help="folder that holds stage.json")
    parser.add_argument("--player", type=Path, required=True)
    parser.add_argument("--label", default="desktop")
    parser.add_argument("--size", default="1280x720", help="window size in logical pixels")
    parser.add_argument("--frames", type=int, default=900, help="frames drawn before the reading")
    parser.add_argument("--scale", type=float, help="hold the resolution at this share of the window, 0.46 to 1")
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--profile", choices=["compact", "standard"])
    args = parser.parse_args()

    stage = json.loads((args.stage / "stage.json").read_text())
    views = stage["export"].get("views") or {}
    if not views:
        raise SystemExit("the stage has no held views. Run character_stage.py with --export-view")
    out = args.stage / f"desktop-{args.label}"
    out.mkdir(parents=True, exist_ok=True)
    rows = {}
    for name, view in views.items():
        # The player writes script outputs beside the script.
        steps = [
            {"wait": {"node": "begin"}, "press": "begin"},
            {"wait": {"phase": "playing", "frames": args.frames}},
            {"inspect": f"{name}.json"},
            {"capture": f"{name}.png"},
            {"exit": True},
        ]
        script = out / f"{name}.steps.json"
        script.write_text(json.dumps(steps))
        runs = []
        for _ in range(max(1, args.repeat)):
            with tempfile.TemporaryDirectory() as data:
                if args.scale is not None:
                    # The player's own preference, as its settings screen stores it.
                    store = Path(data) / "storage"
                    store.mkdir()
                    (store / "game.renderer.resolution.json").write_text(f"{args.scale:g}")
                command = [str(args.player), view["path"], "--data", data, "--size", args.size, "--audio", "null", "--script", str(script)]
                if args.profile:
                    command += ["--profile", args.profile]
                run = subprocess.run(command, capture_output=True, text=True, timeout=600)
            if run.returncode:
                raise SystemExit(f"{name}: the player left with {run.returncode}\n{run.stderr[-2000:]}")
            runs.append(json.loads((out / f"{name}.json").read_text()))
        cost = lambda state: state["metrics"]["cadence"].get("p80") or 0.0
        runs.sort(key=cost)
        state = runs[len(runs) // 2]
        (out / f"{name}.json").write_text(json.dumps(state, indent=1))
        metrics = state["metrics"]
        graphics = metrics["graphics"]
        rows[name] = {
            "camera": view["camera"],
            "frameMs": metrics["frameMs"],
            "gpu": metrics["cadence"],
            "gpuMsP80Runs": [round(cost(r), 2) for r in runs],
            "resolution": metrics["resolution"],
            "internal": graphics.get("internal"),
            "memoryMiB": round(graphics["memory"] / 2**20, 1) if isinstance(graphics.get("memory"), (int, float)) else graphics.get("memory"),
            "profile": graphics.get("profile"),
            "closeUps": graphics.get("closeUps"),
            "device": graphics.get("device"),
            "capture": f"{name}.png",
        }
        gpu = rows[name]["gpu"]
        print(name, "frame", metrics["frameMs"], "gpu", {k: gpu[k] for k in gpu if k.startswith("p")} if isinstance(gpu, dict) else gpu)
    report = {"player": str(args.player), "size": args.size, "frames": args.frames, "scale": args.scale, "repeat": args.repeat,
              "profile": args.profile, "views": rows}
    (out / "desktop.json").write_text(json.dumps(report, indent=1))
    print(out / "desktop.json")


if __name__ == "__main__":
    main()
