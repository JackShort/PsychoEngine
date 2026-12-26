"""Measure example scenes in the desktop player.

  python3 tests/e2e/scene_speed.py scenes --out target/scene-speed
  python3 tests/e2e/scene_speed.py desktop target/scene-speed/canopy --modes 1080p,1440p
  python3 tests/e2e/scene_speed.py cold target/scene-speed/canopy

`scenes` authors and exports the fixtures below. `desktop` plays one export at
full internal resolution and prints GPU time per pass, CPU time, memory and
launch stages. With an NVIDIA card it also samples the GPU clock during every
read, because a mostly idle GPU lowers its clock and every pass then takes
longer. A camera that stands still keeps its shadow maps: `--move` with
`--lens` measures one that travels. `--parts` names all GPU work of a frame,
plugins included, and leaves a trace for a viewer. `cold` starts a copy of the player under a new name, for which the
driver has no compiled shaders, and counts the busy threads each second.

Needs `scripts/native.sh`, and `scripts/build.sh` for `scenes`.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import threading
import time
import uuid

root = Path(__file__).resolve().parents[2]
SCENES = {"courtyard": "bench-courtyard", "canopy": "bench-canopy", "highland": "highland", "showcase": "v030-showcase",
          "climate": "climate", "water": "water", "particles": "particles", "empty": None}
PASSES = "culling shadowNear shadowFar giUpdate forward pyramid atmosphere reconstruct bloom transfer".split()
EMPTY = """// @use scene
begin("Empty","Fixed cost of a frame: one slab and one box.",{sun:[-.5,.6,-.4],sunStrength:4,vegetation:0,fog:0,clouds:0},
 {state:{},sdk:{version:1},controls:{move:false},ui:{title:"Empty"}},[0,2,8],[0,1,0],50,{form:"void",water:"dry"})
shape("slab",[0,-.1,0],{kind:"box",size:[20,.2,20],color:"#8d8b84"})
shape("box",[0,.5,0],{kind:"box",size:[1,1,1],color:"#c8c2b7"})
return await assemble()
"""


def player():
    default = root/"target/native"/("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player")
    return Path(os.environ.get("DESKTOP_PLAYER", default)).resolve()


def content(path):
    """The files to play: an export made by `scenes`, or any unpacked app."""
    path = Path(path).resolve()
    found = sorted(path.glob("*/dist/web/manifest.json"))
    return found[0].parent if found else path


def prepare(source, name, fixture):
    """Copy a fixture. The desktop player needs an interface, so add an empty one where it has none."""
    fixtures = root/"tests/fixtures"
    for suffix in (".psy", ".game.psy", ".data.json"):
        if fixture and (fixtures/(fixture+suffix)).exists():
            shutil.copy(fixtures/(fixture+suffix), source/(name+suffix))
    for suffix in (".ui", ".assets", ".modules"):
        if fixture and (fixtures/(fixture+suffix)).is_dir():
            shutil.copytree(fixtures/(fixture+suffix), source/(name+suffix), dirs_exist_ok=True)
    if not fixture:
        (source/(name+".psy")).write_text(EMPTY)
        (source/(name+".game.psy")).write_text("function step(f){return {state:{}}}\nreturn {step}\n")
    interface = source/(name+".ui")
    if not interface.exists():
        interface.mkdir()
        (interface/"config.json").write_text('{"version":1}')
        (interface/"game.jsx").write_text('function handle(e,s,u){}\nfunction view(v){return <screen id="hud"><text>Test</text></screen>}\n')
        (interface/"game.css").write_text("text{color:#fff;font-size:12px}\n")


def scenes(args):
    source = args.out.resolve()/"source"
    source.mkdir(parents=True, exist_ok=True)
    names = args.only.split(",") if args.only else list(SCENES)

    def export(name):
        prepare(source, name, SCENES[name])
        run = subprocess.run([sys.executable, "-B", str(root/"scripts/author.py"), str(source/(name+".psy")),
                              "--engine", str(args.engine), "--out", str(args.out/name), "--skip-routes"],
                             capture_output=True, text=True, cwd=root)
        print(name, "exported" if not run.returncode else run.stderr[-1500:], flush=True)
        return run.returncode
    with ThreadPoolExecutor(3) as pool:
        sys.exit(any(list(pool.map(export, names))))


class Clock:
    """GPU clock, memory clock, load and power, ten times a second. Empty without nvidia-smi."""
    def __init__(self):
        self.rows, self.process = [], None
        if shutil.which("nvidia-smi"):
            self.process = subprocess.Popen(
                ["nvidia-smi", "--query-gpu=clocks.gr,clocks.mem,utilization.gpu,power.draw",
                 "--format=csv,noheader,nounits", "-lms", "100"], stdout=subprocess.PIPE, text=True)
            threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        for line in self.process.stdout:
            try:
                self.rows.append([time.time(), *map(float, line.split(","))])
            except ValueError:
                pass

    def mean(self, end, seconds=.7):
        rows = [r[1:] for r in self.rows if end-seconds < r[0] <= end]
        return dict(zip(["coreMHz", "memoryMHz", "load", "watts"], (round(statistics.mean(c)) for c in zip(*rows)))) if rows else None

    def stop(self):
        if self.process:
            self.process.kill()


def platform(name, **data):
    return {"command": {"kind": "platform", "name": name, "data": data}}


def start(work, steps, binary, scene, *flags, key=None):
    """Play `steps`. A game with its own menu starts on a key instead of the start command."""
    work.mkdir(parents=True, exist_ok=True)
    begin = {"tap": key} if key else platform("start")
    (work/"script.json").write_text(json.dumps(
        [{"wait": {"frames": 30}}, begin, {"wait": {"phase": "playing"}}, *steps, {"exit": True}]))
    return subprocess.Popen([str(binary), str(scene), *flags, "--audio", "null", "--data", str(work/"data"),
                             "--script", str(work/"script.json")], cwd=work, stderr=open(work/"error.txt", "w"))


def moved(lens, step, frames):
    """The lens after `frames` steps of the same few metres."""
    offset = [float(v)*frames for v in step.split(",")]
    return lens | {k: [a+b for a, b in zip(lens[k], offset)] for k in ("eye", "target")}


def parts(path, frames):
    """GPU milliseconds of an average frame by name, the dearest first, from a trace of the player."""
    total, whole, rest = {}, 0, 0
    for event in json.loads(path.read_text())["traceEvents"]:
        if event.get("cat") != "gpu" or event["args"]["frame"] not in frames:
            continue
        if event["name"] == "Device frame":
            # Some work is submitted ahead of the frame.
            whole += event["dur"]/1000+event["args"]["aheadMs"]
            rest += event["args"]["unnamedMs"]
        else:
            total[event["name"]] = total.get(event["name"], 0)+event["dur"]/1000
    if not whole:
        return None
    named = {name: round(ms/len(frames), 3) for name, ms in sorted(total.items(), key=lambda p: -p[1])}
    return dict(ms=named, unnamedMs=round(rest/len(frames), 3), namedShare=round(1-rest/whole, 4))


def desktop(args):
    work = root/"target/scene-speed/runs"/uuid.uuid4().hex[:8]
    modes = args.modes.split(",")
    steps = [platform("frameLimit", hz=60), platform("resolution", scale=1)]
    if args.parts:
        steps += [platform("measureGpu", on=True)]
    for mode in modes:
        steps += [platform("outputResolution", mode=mode), {"wait": {"frames": 90}}]
        if args.lens:
            steps += [platform("camera", lens=json.loads(args.lens), cut=True), {"wait": {"frames": 60}}]
        for k in range(args.reads):
            if args.move:
                for n in range(k*40, k*40+40):
                    steps += [platform("camera", lens=moved(json.loads(args.lens), args.move, n), cut=False), {"wait": {"frames": 1}}]
            else:
                steps += [{"wait": {"frames": 40}}]
            steps += [{"inspect": f"{mode}-{k}.json"}]
        if args.parts:
            steps += [{"trace": f"{mode}-trace.json"}]
    clock = Clock()
    flags = ["--window-mode", args.window, "--size", args.size]
    if args.profile:
        flags += ["--profile", args.profile]
    process = start(work, steps, player(), content(args.scene), *flags, key=args.key)
    try:
        process.wait(args.timeout)
    finally:
        clock.stop()
        process.kill()
    assert not process.returncode, (work/"error.txt").read_text()[-2000:]
    out = {}
    for mode in modes:
        frames, reads, cpu = {}, [], []
        for k in range(args.reads):
            path = work/f"{mode}-{k}.json"
            state = json.loads(path.read_text())
            assert not state["errors"], state["errors"]
            graphics = state["metrics"].get("graphics")
            assert graphics, "This game runs in its own interface shell, which reports no GPU times. Measure it in the browser."
            gpu = graphics.get("gpu") or []
            rows = [gpu[i:i+12] for i in range(0, len(gpu)-11, 12) if gpu[i+1] and gpu[i+1] > 0]
            frames.update((r[0], r) for r in rows)
            if graphics.get("cpu"):
                cpu.append(sum(graphics["cpu"]))
            if rows:
                reads.append(dict(gpuMs=round(statistics.median(r[1] for r in rows), 2), **(clock.mean(path.stat().st_mtime) or {})))
        median = lambda column: round(statistics.median(r[column] or 0 for r in frames.values()), 2)
        passes = {name: median(i+2) for i, name in enumerate(PASSES)}
        total = median(1)
        geometry = graphics.get("geometry") or {}
        visuals, land = geometry.get("visuals") or {}, geometry.get("landscape")
        out[mode] = dict(internal=graphics["internal"][:2], frames=len(frames), gpuMs=total, passes=passes,
                         unnamedMs=round(total-sum(passes.values()), 2), cpuMs=round(statistics.median(cpu), 2) if cpu else None,
                         intervalMs=state["metrics"]["frameMs"], memoryMiB=round((graphics.get("memory") or 0)/2**20),
                         triangles=visuals.get("triangles"), shadowTriangles=visuals.get("shadowTriangles"),
                         landscape=land and {k: land[k] for k in ("patches", "groundTriangles", "coverTriangles", "shadowTriangles", "bytes")},
                         sunShadows={c["name"]: c["action"] for c in visuals.get("shadowCascades") or []}, reads=reads)
        if args.parts:
            trace = work/f"{mode}-trace.json"
            out[mode] |= dict(parts=parts(trace, set(map(int, frames))), trace=str(trace))
    print(json.dumps(dict(scene=str(args.scene), device=graphics["device"].get("name"), backend=graphics["device"].get("backend"),
                          launchMs=state["startup"]["launch"],
                          tier=graphics.get("tier"), pools=graphics.get("memoryPools"), modes=out), indent=1))


def processor_seconds(process):
    """Processor time a running or finished child used. Windows only."""
    if os.name != "nt":
        return 0.
    import ctypes
    from ctypes import wintypes
    times = [wintypes.FILETIME() for _ in range(4)]
    ctypes.windll.kernel32.GetProcessTimes(wintypes.HANDLE(int(process._handle)), *map(ctypes.byref, times))
    return sum((t.dwHighDateTime << 32) | t.dwLowDateTime for t in times[2:])/1e7


def cold(args):
    work = root/"target/scene-speed/runs"/uuid.uuid4().hex[:8]
    work.mkdir(parents=True)
    binary = work/("cold-"+work.name+player().suffix)
    shutil.copy(player(), binary)
    process = start(work, [{"wait": {"frames": 60}}, {"inspect": "launch.json"}], binary, content(args.scene))
    began, busy, last = time.time(), [], 0.
    try:
        while process.poll() is None and time.time()-began < args.timeout:
            time.sleep(1)
            now = processor_seconds(process)
            busy.append(round(now-last, 1))
            last = now
    finally:
        process.kill()
        process.wait()
        binary.unlink()
    assert not process.returncode, (work/"error.txt").read_text()[-2000:]
    launch = json.loads((work/"launch.json").read_text())["startup"]["launch"]
    print(json.dumps(dict(scene=str(args.scene), launchMs=launch, processorSeconds=round(sum(busy), 1), busyThreads=busy)))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    one = commands.add_parser("scenes")
    one.add_argument("--out", type=Path, default=root/"target/scene-speed")
    one.add_argument("--engine", type=Path, default=root/"target/release/engine")
    one.add_argument("--only", help="comma-separated names from: "+", ".join(SCENES))
    one.set_defaults(run=scenes)
    one = commands.add_parser("desktop")
    one.add_argument("scene", type=Path)
    one.add_argument("--modes", default="1080p,1440p", help="output resolutions of the player's video settings, or native")
    one.add_argument("--lens", help="fixed camera as JSON with eye, target and fov")
    one.add_argument("--move", help="metres the --lens moves in each measured frame, as X,Y,Z")
    one.add_argument("--key", help="key that starts the game, such as Enter, for one that opens in its own menu")
    one.add_argument("--profile", help="quality tier, or auto for the one the graphics card gets. Without it a scripted run uses the project's tier or Standard")
    one.add_argument("--reads", type=int, default=5)
    one.add_argument("--parts", action="store_true", help="time all GPU work by name")
    one.add_argument("--window", default="borderless")
    one.add_argument("--size", default="1280x720", help="window size with --window windowed")
    one.add_argument("--timeout", type=float, default=150)
    one.set_defaults(run=desktop)
    one = commands.add_parser("cold")
    one.add_argument("scene", type=Path)
    one.add_argument("--timeout", type=float, default=170)
    one.set_defaults(run=cold)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
