"""Compare the two exported browser players with identical city geometry.

Run with --rust-home /path/to/main --rust-engine /path/to/main/target/release/engine
and --out target/city-run, or supply --rust-web and --venom-web export roots.
Use an empty output directory. The JSON files include raw samples and reports.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess

from linked_turn import ROOT, add_city
from author import Client, await_build
from output_switch import png


def moving_roster(project):
    """Replace the last thousand buildings with two opposing moving groups.

    Motion, culling and rendering are live. No AI, collisions or weapon
    effects are present, so these timings cover only those three costs.
    """
    path = project / "scenes/main.scene.json"
    scene = json.loads(path.read_text())
    for i in range(1000):
        group = 1 if i < 500 else -1
        x = ((i % 25) - 12) * .45
        z = group * (1 + ((i % 500) // 25) * .42)
        scene["entities"].append(dict(id=f"unit{i}", name="Unit", tags=[],
            components=dict(
                Transform=dict(translation=[x, .45, z], rotation=[0, 0, 0, 1], scale=[1, 1, 1]),
                Visual=dict(kind="box", color="#c26930" if group > 0 else "#2569b4",
                            size=[.23, .7, .27]),
                Driver={},
                Body=dict(kind="dynamic", shape=dict(type="sphere", radius=.11),
                          mask=0, terrain=False, gravityScale=0,
                          velocity=[group * .1, 0, group * -.5]))))
    assert len(scene["entities"]) == 24265
    path.write_text(json.dumps(scene, separators=(",", ":")))


def export(engine, home, base, moving=False):
    """Register an already authored project in a new database on each side."""
    base.mkdir()
    client = Client(engine.resolve(), base / "state")
    client.env.update(ENGINE_HOME=str(home.resolve()), ENGINE_RESIDENT="0")
    template, project = base / "blank", base / "city"
    client("project.create", path=str(template), id="city", template="blank", requestKey="city")
    shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine", "dist"))
    add_city(project, roster=1000 if moving else 0, foreground=0)
    if moving:
        moving_roster(project)
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    job = await_build(client, client("build.create", revision=opened["revision"],
                                     requestKey="build"), timeout=1600)
    if job["state"] != "succeeded":
        raise RuntimeError(job)
    client("export.web", build=job["build"], path="dist/web", requestKey="web")
    return project / "dist/web"


def f32(text):
    # The players read transforms and visual sizes into 32-bit floats.
    return struct.unpack("<f", struct.pack("<f", float(text)))[0]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check_projects(roots, moving=False):
    projects = {}
    inputs = {}
    for label, root in roots.items():
        (app,) = root.glob("app-*")
        world = (app / "world.json").read_bytes()
        projects[label] = json.loads(world, parse_float=f32)
        inputs[label] = dict(build=app.name, world=sha(world),
                             wasm=sha((app / "player_bg.wasm").read_bytes()),
                             js=sha((app / "player.js").read_bytes()),
                             mesh=sha((app / "scenery/foundation.mesh").read_bytes()))
    rust, venom = projects["rust"], projects["venom"]
    assert rust["game"] == venom["game"], "different game settings"
    for p in (rust, venom):
        entities = p["scene"]["entities"]
        assert len(entities) == 24265
        assert sum("Body" in e["components"] for e in entities) == (1000 if moving else 0)
    for a, b in zip(rust["scene"]["entities"], venom["scene"]["entities"]):
        assert a == b, (a, b)
    assert inputs["rust"]["mesh"] == inputs["venom"]["mesh"], "different foundation mesh"
    return inputs


def compare_images(a, b):
    one, two = png(a), png(b)
    assert one[:3] == two[:3] and one[:2] == (960, 540)
    w, h, n, rows = one
    x, y = b"".join(rows), b"".join(two[3])
    assert len(x) == len(y) == w * h * n
    if x == y:
        return dict(changed=0, maxError=0, meanError=0)
    total = changed = maximum = 0
    for i in range(0, len(x), n):
        red, green, blue = (abs(x[i+k] - y[i+k]) for k in range(3))
        total += red + green + blue
        changed += bool(red or green or blue)
        maximum = max(maximum, red, green, blue)
    return dict(changed=changed, maxError=maximum, meanError=total / (w*h*3))


def workload(row):
    report = row["report"]
    objects = report["geometry"]["visuals"]
    up = report["shading"]["upscaling"]
    return dict(adapter=row["info"]["adapter"], tick=row["tick"], size=report["internal"],
                entities=objects["entities"], visible=objects["visible"],
                triangles=objects["opaqueTriangles"], opaque=report["opaqueTriangles"],
                shadows=report["shading"]["sunShadows"]["refresh"]["totalCascadePasses"],
                screenSpaceGi=report["shading"]["screenSpaceGi"],
                parallax=report["shading"]["parallax"],
                upscaling={k: up[k] for k in ("mode", "internal", "resolve", "scale", "active",
                                              "rcasEnabled", "rcasGain", "jitterPhases")})


def measure(roots, out, clock, args):
    # Two independent runs for each player with reversed order to expose
    # order effects and within-engine variation.
    samples, problems, digests = [], [], {}
    for i, label in enumerate(["venom", "rust", "rust", "venom"]):
        prefix = out / f"{clock}-{i}-{label}"
        orders = "orders.venom" if label == "venom" else "orders.psbc"
        subprocess.run(["node", Path(__file__).with_name("city-parity.mjs"),
                        roots[label], prefix, orders, clock, str(args.frames), str(args.warmup),
                        "replay" if args.replay else "frames", "orbit" if args.orbit else "static"],
                       cwd=ROOT, check=True, timeout=max(240, args.frames + args.warmup))
        row = json.loads(prefix.with_suffix(".json").read_text())
        work = workload(row)
        if work["visible"] == 0 or not work["triangles"] or work["size"][:2] != [960, 540]:
            problems.append(f"{prefix.name} has an invalid picture")
        if samples and work != samples[0]["workload"]:
            problems.append(f"{prefix.name} submitted different work")
        if args.replay:
            for tick, digest in row["replay"]["forward"].items():
                if digest != digests.setdefault(tick, digest):
                    problems.append(f"{prefix.name} produced a different digest at tick {tick}")
        samples.append(dict(engine=label, file=prefix.name, workload=work, **row["summary"]))
    pixels = {}
    for a, b in [(0, 1), (3, 2), (0, 3), (1, 2)]:
        diff = compare_images(*(out / (samples[i]["file"] + ".png") for i in (a, b)))
        pixels[f"{a}-{b}"] = diff
        if diff["maxError"] > args.channel_tolerance:
            problems.append(f"{clock} frames {a} and {b} differ by {diff['maxError']} levels")
    print(clock, "pixel differences", pixels, flush=True)
    return dict(samples=samples, pixels=pixels, problems=problems)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--rust-engine", type=Path)
    parser.add_argument("--rust-home", type=Path)
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--rust-web", type=Path)
    parser.add_argument("--venom-web", type=Path)
    parser.add_argument("--clock", choices=["tick", "omitted", "fixed"], action="append")
    parser.add_argument("--warmup", type=int, default=60)
    parser.add_argument("--frames", type=int, default=96)
    parser.add_argument("--moving", action="store_true",
                        help="use 1,000 moving dynamic bodies within the same total entity count")
    parser.add_argument("--orbit", action="store_true",
                        help="orbit the camera by a quarter degree per tick")
    parser.add_argument("--replay", action="store_true",
                        help="also compare 3,106 ticks, cache growth and eight forward and backward seeks")
    parser.add_argument("--channel-tolerance", type=int, default=0,
                        help="maximum absolute per-channel difference, default zero")
    args = parser.parse_args()
    if not args.rust_web and not (args.rust_engine and args.rust_home):
        parser.error("provide --rust-home and --rust-engine or an existing --rust-web")
    if min(args.frames, args.warmup) < 1 or not 0 <= args.channel_tolerance <= 255:
        parser.error("use positive frame counts and a byte-sized channel tolerance")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        parser.error("choose an empty output directory")
    roots = dict(rust=args.rust_web or export(args.rust_engine, args.rust_home, out / "rust", args.moving),
                 venom=args.venom_web or export(args.engine, ROOT, out / "venom", args.moving))
    roots = {label: path.resolve() for label, path in roots.items()}
    report = dict(artifacts=check_projects(roots, args.moving), channelTolerance=args.channel_tolerance,
                  moving=args.moving, orbit=args.orbit, runs={})
    if args.replay:
        states = subprocess.run(["node", Path(__file__).with_name("city-actors.mjs"),
                                 roots["rust"], roots["venom"]],
                                cwd=ROOT, text=True, capture_output=True, timeout=120)
        if states.returncode:
            raise RuntimeError(states.stderr or states.stdout)
        report["actors"] = json.loads(states.stdout)
        workers = subprocess.run(["node", Path(__file__).with_name("city-worker.mjs"),
                                  *(next(path.glob("app-*")) for path in roots.values())],
                                 cwd=ROOT, text=True, capture_output=True, timeout=120)
        if workers.returncode:
            raise RuntimeError(workers.stderr or workers.stdout)
        report["worker"] = json.loads(workers.stdout)
        inputs = subprocess.run(["node", Path(__file__).with_name("city-inputs.mjs"),
                                 *(next(path.glob("app-*")) for path in roots.values())],
                                cwd=ROOT, text=True, capture_output=True, timeout=120)
        if inputs.returncode:
            raise RuntimeError(inputs.stderr or inputs.stdout)
        report["inputs"] = json.loads(inputs.stdout)
        params = subprocess.run(["node", Path(__file__).with_name("city-params.mjs"),
                                 *(next(path.glob("app-*")) for path in roots.values())],
                                cwd=ROOT, text=True, capture_output=True, timeout=120)
        if params.returncode:
            raise RuntimeError(params.stderr or params.stdout)
        report["params"] = json.loads(params.stdout)
    errors = []
    for clock in dict.fromkeys(args.clock or ["tick", "omitted"]):
        result = measure(roots, out, clock, args)
        errors.extend(result["problems"])
        report["runs"][clock] = result
        (out / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")
    if errors:
        raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    main()
