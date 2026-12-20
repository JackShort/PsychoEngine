"""Measure the dense scene of tests/e2e/dense_geometry.py in the desktop player.

Exports both builds natively, then plays each in a window from a script that
starts the game, fixes the resolution scale at 1 and holds the camera on the
shots tests/e2e/cluster-measure.mjs --shots dense uses. Each shot reads several
inspections; each carries the pass timings since the last report and the
geometry report. Runs repeat and alternate which build goes first.

Needs a player built by scripts/native.sh. DESKTOP_PLAYER names another one.

  python3 tests/e2e/dense_desktop.py --out target/dense-check [--repeat 3]
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess

import sys as _sys; from pathlib import Path as _Path; _sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "plugins"))
from visual_diagnostics import Client, root

SHOTS = {
    "street": dict(eye=[0, 2, 8], target=[0, 2, -40], fov=45),
    "aerial": dict(eye=[0, 32, 26], target=[0, 0, -21], fov=50),
    "edge": dict(eye=[-44, 3, 12], target=[10, 2, -30], fov=45),
    "far": dict(eye=[0, 12, 150], target=[0, 2, -21], fov=45),
    "away": dict(eye=[0, 2, 8], target=[0, 2, 60], fov=45),
}
READS = 8


def export(c, state, name):
    out = c("export.native", build=state["build"], path="dist/desktop-" + name, requestKey="native-" + name)
    return Path(out["executable"])


def script(work):
    platform = lambda name, **data: {"command": {"kind": "platform", "name": name, "data": data}}
    steps = [{"wait": {"frames": 30}}, platform("start"), {"wait": {"phase": "playing"}},
             platform("resolution", scale=1), {"wait": {"frames": 60}}]
    for shot, lens in SHOTS.items():
        steps += [platform("camera", lens=lens, cut=True), {"wait": {"frames": 96}}]
        for k in range(READS):
            steps += [{"wait": {"frames": 33}}, {"inspect": "%s-%d.json" % (shot, k)}]
    steps += [{"exit": True}]
    (work/"script.json").write_text(json.dumps(steps))


def play(binary, work, size):
    work.mkdir(parents=True, exist_ok=True)
    script(work)
    proc = subprocess.run([str(binary), "--size", size, "--audio", "null", "--data", str(work/"data"),
                           "--script", str(work/"script.json")], capture_output=True, text=True, timeout=900, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    shots = {}
    for shot in SHOTS:
        rows, cut, triangles, memory, internal, update = {}, [], [], [], None, []
        for k in range(READS):
            state = json.loads((work/("%s-%d.json" % (shot, k))).read_text())
            assert state["phase"] == "playing" and not state["errors"], state["errors"]
            g = state["metrics"]["graphics"]
            gpu = g.get("gpu") or []
            for i in range(0, len(gpu) - 11, 12):
                row = gpu[i:i+12]
                if row[1] and row[1] > 0:
                    rows[row[0]] = row
            v = g["geometry"]["visuals"]
            triangles.append(v["triangles"])
            if v.get("refinement"):
                cut.append(v["refinement"].get("cpuMs") or 0.)
            memory.append(g["memory"])
            if g.get("cpu"):
                update.append(g["cpu"][1])
            internal = g["internal"]
        total = sorted(r[1] for r in rows.values())
        shots[shot] = dict(frames=len(total), gpuMs=statistics.median(total) if total else None,
                           gpuP95=total[int(.95*len(total))] if total else None,
                           triangles=statistics.median(triangles), memory=statistics.median(memory),
                           cutCpuMs=statistics.median(cut) if cut else None, internal=internal,
                           updateCpuMs=statistics.median(update) if update else None,
                           resolution=state["metrics"]["resolution"])
        print(work.name.ljust(22), shot.ljust(7), "gpu p50 %.3f" % (shots[shot]["gpuMs"] or -1),
              "frames", len(total), "triangles", shots[shot]["triangles"], "internal", internal,
              "cut cpu %.4f" % (shots[shot]["cutCpuMs"] or 0), "update cpu %.3f" % (shots[shot]["updateCpuMs"] or 0), flush=True)
    return shots


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--size", default="960x540")
    args = parser.parse_args()
    out = args.out.resolve()
    states = {"clustered": json.loads((out/"state.json").read_text()),
              "conventional": json.loads((out/"state-conventional.json").read_text())}
    c = Client(args.engine.resolve(), out/"state")
    c.session = states["clustered"]["session"]
    binaries = {name: export(c, state, name) for name, state in states.items()}
    if os.environ.get("DESKTOP_PLAYER"):
        print("player", os.environ["DESKTOP_PLAYER"])
    runs = []
    for run in range(args.repeat):
        order = list(binaries) if run % 2 == 0 else list(binaries)[::-1]
        for name in order:
            runs.append(dict(run=run, label=name, shots=play(binaries[name], out/"desktop"/("%s-%d" % (name, run)), args.size)))
    summary = {}
    for name in binaries:
        summary[name] = {}
        for shot in SHOTS:
            values = [r["shots"][shot]["gpuMs"] for r in runs if r["label"] == name]
            summary[name][shot] = dict(gpuMs=statistics.median(values), gpuRange=[min(values), max(values)], runs=values,
                                       triangles=[r["shots"][shot]["triangles"] for r in runs if r["label"] == name][0],
                                       cutCpuMs=statistics.median([r["shots"][shot]["cutCpuMs"] or 0. for r in runs if r["label"] == name]),
                                       updateCpuMs=statistics.median([r["shots"][shot]["updateCpuMs"] or 0. for r in runs if r["label"] == name]),
                                       memory=[r["shots"][shot]["memory"] for r in runs if r["label"] == name][0])
            print("summary", name.ljust(13), shot.ljust(7), "gpu %.2f range %.2f-%.2f" % (summary[name][shot]["gpuMs"], *summary[name][shot]["gpuRange"]),
                  "triangles", summary[name][shot]["triangles"], flush=True)
    (out/"desktop-measure.json").write_text(json.dumps(dict(size=args.size, runs=runs, summary=summary), indent=1))
    print("wrote", out/"desktop-measure.json")


if __name__ == "__main__":
    main()
