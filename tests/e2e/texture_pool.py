"""Play a scene whose textures need several times the texture pool.

Twenty plates carry a distinct image each: sixteen at 2048 texels, in the
optional detail arrays, and four at 4096, in virtual tiles. All have the same
fine grid, so a lower mip shows as a soft or grey plate. One build has the
default pools. The other limits the texture pool to 48 MiB, 8 of them for
tiles.

The desktop player holds a wide view, closes in on one plate, returns, and
closes in on another. The small pool must stay inside its limit, load what is
largest on screen, blur the rest, and settle: the same view held for two
seconds loads and drops nothing. What automatic resolution looks at must be
the same with both pools. The large pool must hold everything. A third run
lowers the graphics memory while the game plays, as the operating system does
for another program, and gives it back.

Needs scripts/native.sh, or DESKTOP_PLAYER, and scripts/build.sh. Look at the
captures too: `--out` keeps them. A folder of its own is removed when it passes.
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
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root  # noqa: E402
from output_switch import png as read_png  # noqa: E402
from virtual_texturing import build, png  # noqa: E402

POOL = 48
CACHE = 8
ARRAYS, TILES = 16, 4
COLUMNS = 5
MIB = 1 << 20


def image(index, edge):
    """Dark lines every 8 texels over two shades of one hue, and a border."""
    hue = [(210, 90, 70), (80, 160, 90), (80, 110, 200), (200, 170, 70), (150, 90, 180), (70, 170, 180)][index % 6]
    shade = 1 - .06 * (index // 6)
    light = bytes(round(c * shade) for c in hue)
    deep = bytes(round(c * shade * .55) for c in hue)
    dark = bytes([16, 16, 16])
    cell = edge // 16
    line = lambda a, b: b"".join((dark + (a if x // cell % 2 else b) * 7) for x in range(0, edge, 8))
    even, odd, rule = line(light, deep), line(deep, light), dark * edge
    return png([(0, rule if y % 8 == 0 else (even if y // cell % 2 else odd)) for y in range(edge)], edge)


def place(i):
    """Plates fill the screen from a camera above their middle."""
    return [(i % COLUMNS - 2) * 2.1, .02, (i // COLUMNS - 1.5) * 2.1]


def above(i, height):
    x, _, z = place(i)
    return dict(eye=[x, height, z + .3], target=[x, 0, z], fov=50)


WIDE = dict(eye=[0, 8.6, .4], target=[0, 0, 0], fov=50)


def author(engine, out):
    c = Client(engine, out / "state")
    stage = out / "project"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session, revision = opened["session"], opened["revision"]
    edges = [2048] * ARRAYS + [4096] * TILES
    (stage / "assets").mkdir(exist_ok=True)
    with ThreadPoolExecutor(6) as pool:
        images = list(pool.map(lambda p: image(*p), enumerate(edges)))
    plates = []
    for i, edge in enumerate(edges):
        name = f"plate{i}"
        (stage / "assets" / (name + ".png")).write_bytes(images[i])
        revision = c("asset.import", base=revision, id=name, path=f"assets/{name}.png", author="Engine test",
                     license="Original generated fixture", distribute=True, requestKey="import-" + name,
                     settings=dict(kind="surface", textureEdge=edge))["revision"]
        plates.append(dict(op="create", id=name, at=place(i),
                           components={"Visual": dict(kind="plane", size=[2, 1, 2], uvMeters=[2, 2], material=name)}))
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source="function step(f){return {state:{n:f.tick}}} return {step}"),
        dict(op="ui.set", source=dict(version=1, css="", jsx="""
function view(u){return u.game.phase==="playing"?<screen/>:<screen><button id="begin" autofocus onPress="begin">Start</button></screen>}
function handle(e){if(e.action==="begin")command("start")}""")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=WIDE["eye"])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=WIDE["target"], fov=WIDE["fov"])),
        *plates,
    ]
    revision = c("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    apps = {}
    for name, budgets in (("large", None), ("small", dict(rendering=dict(texturePoolMiB=POOL, virtualCacheMiB=CACHE)))):
        if budgets:
            revision = c("scene.patch", base=revision, requestKey="pool-" + name,
                         ops=[dict(op="game.set", field="budgets", value=budgets)])["revision"]
        job = c("build.create", revision=revision, requestKey="build-" + name)["id"]
        done = c("job.wait", job=job, timeoutMs=300000)
        assert done["state"] == "succeeded", done
        key = done["result"]["build"]
        apps[name] = c("export.web", build=key, path="dist/" + name, requestKey="web-" + name)["path"]
    return apps


def platform(name, **data):
    return {"command": {"kind": "platform", "name": name, "data": data}}


def play(name, app, steps, out, size):
    work = out / name
    work.mkdir(parents=True, exist_ok=True)
    (work / "script.json").write_text(json.dumps([
        {"wait": {"frames": 20}}, platform("frameLimit", hz=60), platform("resolution", scale=1),
        platform("start"), {"wait": {"phase": "playing"}}, *steps, {"exit": True}]))
    default = root / "target/native" / ("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player")
    run = subprocess.run([os.environ.get("DESKTOP_PLAYER", str(default)), app, "--profile", "standard", "--size", size,
                          "--audio", "null", "--data", str(work / "data"), "--script", str(work / "script.json")],
                         capture_output=True, text=True, timeout=240, cwd=work)
    assert not run.returncode, run.stderr[-3000:]
    out = {}
    for path in sorted(work.glob("*.json")):
        if path.name == "script.json":
            continue
        state = json.loads(path.read_text())
        assert not state["errors"], state["errors"]
        g = state["metrics"]["graphics"]
        gpu = g.get("gpu") or []
        out[path.stem] = dict(pool=g["memoryPools"]["textures"], all=g["memoryPools"], internal=g["internal"][:2],
                              frameMs=state["metrics"]["frameMs"], tiles=g.get("virtualTexture"),
                              gpuMs=round(statistics.median(gpu[1::12]), 2) if gpu else None)
    return out


# Loading takes time, not frames: all plates need 12 to 15 seconds on a fast
# PC, and longer while three players run at once.
LOAD = {"ms": 30000}


def view(name, lens, wait={"frames": 200}):
    """Move the camera, let it load, then look twice, two seconds apart."""
    return [platform("camera", lens=lens, cut=True), {"wait": wait}, {"capture": name + ".png"},
            {"inspect": name + ".json"}, {"wait": {"frames": 120}}, {"inspect": name + "-later.json"}]


def contrast(path):
    """Mean step between pixels next to each other, in the middle of the frame."""
    width, height, n, rows = read_png(path)
    band = range(width // 3 * n + 1, width * 2 // 3 * n + 1, n)
    steps = [abs(row[i] - row[i + n]) for row in rows[height // 3:height * 2 // 3:3] for i in band]
    return sum(steps) / len(steps)


def summary(row):
    p = row["pool"]
    return dict(limit=round(p["limit"] / MIB), used=round(p["used"] / MIB, 1), tiles=round(p["tiles"] / MIB, 1),
                arrays=round(p["arrays"] / MIB, 1), evictions=p["evictions"], below=p["belowWanted"],
                internal=row["internal"], gpuMs=row["gpuMs"], frameMs=row["frameMs"])


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--size", default="1280x720")
    parser.add_argument("--prepare", action="store_true", help="author the scenes and stop")
    parser.add_argument("--serial", action="store_true", help="one run at a time, to compare GPU times")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(dir=root / "target", prefix="texture-pool-"))
    out.mkdir(parents=True, exist_ok=True)
    trip = out / "apps.json"
    apps = json.loads(trip.read_text()) if trip.exists() else author(args.engine.resolve(), out)
    trip.write_text(json.dumps(apps))
    print("Prepared", out, flush=True)
    if args.prepare:
        return
    route = [*view("wide", WIDE, LOAD), *view("near-array", above(7, 1.6)), *view("near-tiles", above(17, 1.6)), *view("back", WIDE)]
    memory = [*view("before", WIDE, LOAD), platform("graphicsMemory", mib=160), *view("cut", WIDE), *view("cut-near", above(7, 1.6)),
              platform("graphicsMemory", mib=None), {"wait": {"frames": 660}}, *view("restored", WIDE, LOAD)]
    # Side by side, unless the GPU times matter.
    runs = [("large", apps["large"], route), ("small", apps["small"], route), ("system", apps["large"], memory)]
    with ThreadPoolExecutor(1 if args.serial else len(runs)) as pool:
        large, small, system = pool.map(lambda r: play(*r, out, args.size), runs)
    rows = {k: {n: summary(r) for n, r in v.items()} for k, v in dict(large=large, small=small, system=system).items()}
    (out / "report.json").write_text(json.dumps(rows, indent=1))
    for k, v in rows.items():
        for n, r in v.items():
            print(k, n, json.dumps(r), flush=True)

    for name, row in large.items():
        assert row["pool"]["belowWanted"] == 0 and row["pool"]["evictions"] == 0, (name, row["pool"])
    need = max(r["pool"]["used"] for r in large.values())
    assert need > 2.5 * POOL * MIB, need
    for name, row in small.items():
        pool = row["pool"]
        assert pool["limit"] == POOL * MIB and pool["used"] <= pool["limit"], (name, pool)
        # The other pools hold what they hold with a large texture pool.
        for other in ("geometry", "shadows"):
            assert row["all"][other]["used"] == large[name]["all"][other]["used"], (name, other)
        # Automatic resolution looks only at these two.
        rest = row["all"]["other"]
        assert rest["used"] == large[name]["all"]["other"]["used"] < rest["limit"], (name, rest)
    assert small["wide"]["pool"]["belowWanted"] > 0
    for name in ("wide", "near-array", "near-tiles", "back"):
        a, b = small[name]["pool"], small[name + "-later"]["pool"]
        assert (a["evictions"], a["belowWanted"]) == (b["evictions"], b["belowWanted"]), (name, a, b)
    # A close-up gets the one place at 2K, so its fine grid is as sharp as with
    # the large pool. Its two neighbours at the edges of the screen do not.
    assert small["near-array"]["pool"]["belowWanted"] == 2, small["near-array"]["pool"]
    sharp = {(k, n): contrast(out / k / (n + ".png")) for k in ("large", "small") for n in ("near-array", "near-tiles")}
    print("fine contrast", {" ".join(k): round(v, 2) for k, v in sharp.items()}, flush=True)
    assert 0.95 < sharp["small", "near-array"] / sharp["large", "near-array"] < 1.05, sharp
    # Tiles of a plate over the whole screen need more than the cache holds,
    # so they are coarser, and none is asked for that does not fit.
    assert sharp["small", "near-tiles"] < 0.7 * sharp["large", "near-tiles"], sharp
    tiles = small["near-tiles"]["tiles"]
    assert tiles["blurredLayers"] == 3 and tiles["missingTiles"] == 0 and tiles["requestedTiles"] <= tiles["slots"], tiles
    assert large["near-tiles"]["tiles"]["requestedTiles"] > tiles["slots"], large["near-tiles"]["tiles"]
    for name in ("cut", "cut-near"):
        pool = system[name]["pool"]
        assert pool["used"] <= pool["limit"] < POOL * 2 * MIB, pool
    assert system["cut"]["pool"]["belowWanted"] > 0
    assert system["restored"]["pool"]["belowWanted"] == 0 and system["restored"]["pool"]["limit"] == system["before"]["pool"]["limit"]
    # The system's budget changed for one reason in each direction.
    assert system["restored"]["all"]["systemCuts"] == 1 and system["restored"]["all"]["systemRaises"] == 1
    if args.out:
        print("Texture pool passed:", out)
    else:
        shutil.rmtree(out)
        print("Texture pool passed. --out keeps the captures.")


if __name__ == "__main__":
    main()
