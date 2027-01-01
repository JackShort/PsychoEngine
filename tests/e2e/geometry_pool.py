"""Shrink and grow the clustered geometry pool while a scene plays.

Sixteen dense sheets, each a model of its own, stand in two walls of eight, one
in front of the camera and one behind it. The desktop player looks at both, so
every page loads, and settles on the front wall. A script then lowers the
graphics memory, as the operating system does for another program, and gives it
back:

- To a pool that holds one wall. The allocation must fall within two seconds,
  and the front wall must not change. The back wall must load in its place.
- Back. The allocation must return, and both walls must look as at the start.
- To a pool that cannot hold even one wall. The wall must get coarser, never
  open, and the allocation must still fall. Then back again.

A second run holds the same views with its memory untouched, for comparison.
No frame may take 50 ms because of a change. Another program can hold up a
frame at any time, so the first change and its return are made three times. A
stall that belongs to the change is there every time.

Needs scripts/native.sh, or DESKTOP_PLAYER, and scripts/build.sh. Look at the
captures too: `--out` keeps them.
"""
import argparse
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, workplace  # noqa: E402
from dense_geometry import dense  # noqa: E402
from output_switch import png as read_png  # noqa: E402

MIB = 1 << 20
# What the project asks of the three pools. A script's `mib` gives them 70%
# of that much, shared in these proportions.
TEXTURES, GEOMETRY, SHADOWS = 64, 512, 1152
FRONT = dict(eye=[0, 4.2, 6], target=[0, 4.2, -14], fov=48)
BACK = dict(eye=[0, 4.2, 6], target=[0, 4.2, 26], fov=48)


# The share of a card's memory that the pools may take. A Mac's graphics
# processor uses the computer's own memory, so it is half as much there.
SHARE = .35 if sys.platform == "darwin" else .7


def held(page):
    """The bytes of a listed page on the card: blocks of 256, a word for each
    triangle and one more for every 256 of them."""
    return page["visualBlocks"] * 256 + page["visualIndices"] // 3 * 4 + -(-page["visualIndices"] // 768) * 4


def card(pool):
    """Graphics memory that leaves this many MiB to the geometry pool."""
    return round(pool * (TEXTURES + GEOMETRY + SHADOWS) / GEOMETRY / SHARE)


def author(engine, out, density):
    c = Client(engine, out / "state")
    stage = out / "project"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session, revision = opened["session"], opened["revision"]
    (stage / "assets").mkdir(exist_ok=True)
    names = [f"sheet{k}" for k in range(16)]
    # A few more columns each, so that no two models are the same.
    with ThreadPoolExecutor(6) as pool:
        list(pool.map(lambda k: dense(stage / f"assets/{names[k]}.glb", density + 2 * k, density * 4 // 5), range(16)))
    sheets = []
    for k, name in enumerate(names):
        revision = c("asset.import", base=revision, id=name, path=f"assets/{name}.glb", author="Engine test",
                     license="Original generated fixture", distribute=True, requestKey="import-" + name,
                     settings=dict(visual=True, triangles=500000, clustered=dict(pageKiB=256)))["revision"]
        at = [(k % 4 - 1.5) * 8.1, .1 + k // 4 % 2 * 4.1, -14 if k < 8 else 26]
        sheets.append(dict(op="create", id=name, at=at, components={"Visual": dict(kind="model", asset=name)}))
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="game.set", field="budgets", value=dict(rendering=dict(
            tier="high", texturePoolMiB=TEXTURES, geometryPoolMiB=GEOMETRY, shadowPoolMiB=SHADOWS))),
        dict(op="script.set", id="game", source='@deterministic\npub fn step(_state: str, input: str) -> Result<str, str> {\n    let ci = std.json.Cursor.new(input)\n    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n    .Ok("{\\"state\\":{\\"n\\":${tick}}}")\n}\n'),
        dict(op="ui.set", source=dict(version=1, css="", jsx="""
function view(u){return u.game.phase==="playing"?<screen/>:<screen><button id="begin" autofocus onPress="begin">Start</button></screen>}
function handle(e){if(e.action==="begin")command("start")}""")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=FRONT["eye"])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=FRONT["target"], fov=FRONT["fov"])),
        *sheets,
    ]
    revision = c("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    job = c("build.create", revision=revision, requestKey="build")["id"]
    done = c("job.wait", job=job, timeoutMs=600000)
    assert done["state"] == "succeeded", done
    return c("export.web", build=done["result"]["build"], path="dist/web", requestKey="web")["path"]


def platform(name, **data):
    return {"command": {"kind": "platform", "name": name, "data": data}}


def wait(frames):
    return {"wait": {"frames": frames}}


def look(name, lens, frames=240, **until):
    return [platform("camera", lens=lens, cut=True), {"wait": dict(frames=frames, **until)}, {"inspect": name + ".json"}, {"capture": name + ".png"}]


def play(name, app, steps, out, size):
    work = out / name
    work.mkdir(parents=True, exist_ok=True)
    for old in [*work.glob("*.json"), *work.glob("*.png")]:
        old.unlink()
    (work / "script.json").write_text(json.dumps([
        wait(20), platform("frameLimit", hz=60), platform("resolution", scale=1),
        platform("start"), {"wait": {"phase": "playing"}}, *steps, {"exit": True}]))
    default = root / "target/native" / ("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player")
    run = subprocess.run([os.environ.get("DESKTOP_PLAYER", str(default)), app, "--profile", "standard", "--size", size,
                          "--audio", "null", "--data", str(work / "data"), "--script", str(work / "script.json")],
                         capture_output=True, text=True, timeout=420, cwd=work)
    assert not run.returncode, run.stderr[-3000:]
    rows = {}
    for path in work.glob("*.json"):
        if path.name == "script.json":
            continue
        state = json.loads(path.read_text())
        assert not state["errors"], state["errors"]
        g = state["metrics"]["graphics"]
        rows[path.stem] = dict(pool=g["memoryPools"]["geometry"], all=g["memoryPools"], cut=g["geometry"]["visuals"]["refinement"],
                               frames=state["metrics"]["frames"], times=state["metrics"]["frameTime"], gpu=g.get("gpu"))
    return rows


def differ(a, b):
    """Mean difference of two captures, and the share of pixels that differ by
    more than 48 of 255 in some channel. A hole shows the sky or the ground."""
    (width, height, n, left), (_, _, m, right) = read_png(a), read_png(b)
    assert n == m
    total = far = count = 0
    for p, q in zip(left[::2], right[::2]):
        for x in range(0, width * n, n * 2):
            d = [abs(p[x + k] - q[x + k]) for k in range(3)]
            total += sum(d)
            far += max(d) > 48
            count += 1
    return total / count / 3, far / count


def longest(rows, lo, hi):
    """The longest work of a frame between two, on the processor or the card.
    The script's work does not count, nor the wait for the screen, which other
    programs on the card can lengthen."""
    seen = {f["frame"]: f for row in rows.values() for f in row["times"]["long"] if f["frame"] is not None}
    work = lambda f: max(f["ms"] - (f["partsMs"]["script"] or 0) - (f["partsMs"]["acquire"] or 0), (f["gpu"] or {}).get("spanMs") or 0)
    return max((round(work(f), 1) for k, f in seen.items() if lo < k <= hi), default=0)


def watch(name, steps, frames=60):
    """Inspect every second, to know around which frame the pool changed."""
    return [s for k in range(steps) for s in (wait(frames), {"inspect": f"{name}-{k:02}.json"})]


def check(args, out):
    trip = out / "app.json"
    app = json.loads(trip.read_text()) if trip.exists() else author(args.engine.resolve(), out, args.density)
    trip.write_text(json.dumps(app))
    scenery = next(Path(app).glob("app-*/scenery.json"))
    listed = json.loads(scenery.read_text())
    assert listed["visuals"].get("hierarchy") and not listed["visuals"].get("conventional"), listed["visuals"].get("conventional")
    pages = [p for p in listed["pages"] if p["id"] >= 32]
    sizes = [held(p) for p in pages]
    whole, spare = sum(sizes), 2 * max(sizes)
    print("Prepared", out, len(pages), "pages,", round(whole / MIB), "MiB", flush=True)
    if args.prepare:
        return
    one, few = whole / MIB * .62, whole / MIB * .2
    tour = [*look("start-back", BACK, 300), *look("start", FRONT, 300)]
    memory = lambda mib: platform("graphicsMemory", mib=mib)
    # The first inspection of each part comes before its change.
    part = lambda name, mib, steps: [{"inspect": name + "-.json"}, memory(mib), *watch(name, steps)]
    system = [*tour, *part("cut0", card(one), 3), *look("cut", FRONT, 60), *look("cut-back", BACK),
              *part("raise0", None, 13), *look("raised-back", BACK, 60), *look("raised", FRONT),
              *part("cut1", card(one), 3), *part("raise1", None, 13), *part("cut2", card(one), 3), *part("raise2", None, 13),
              *part("tight", card(few), 6), *look("coarse", FRONT, 60),
              *part("raise3", None, 13), *look("again", FRONT, 300)]
    still = [*tour, *look("later-back", BACK), *look("later", FRONT)]
    rows = play("system", app, system, out, args.size)
    base = play("still", app, still, out, args.size)
    (out / "report.json").write_text(json.dumps(dict(system=rows, still=base), indent=1))
    order = [s["inspect"][:-5] for s in system if "inspect" in s]
    for name in order:
        p, c = rows[name]["pool"], rows[name]["cut"]
        print(name, json.dumps(dict(limit=round(p["limit"] / MIB), used=round(p["used"] / MIB, 1), allocated=round(p["allocated"] / MIB, 1),
              resizes=p["resizes"], scale=round(p["errorScale"], 2), evictions=p["evictions"], refused=p["pagesRefused"],
              triangles=c["latest"]["indices"] // 3, long=rows[name]["times"]["longCount"])), flush=True)
    picture = lambda run, name: out / run / (name + ".png")
    pairs = dict(front=("still", "start", "later"), back=("still", "start-back", "later-back"),
                 **{name: ("system", side, name) for name, side in (
                     ("cut", "start"), ("cut-back", "start-back"), ("raised-back", "start-back"), ("raised", "start"),
                     ("coarse", "start"), ("again", "start"))})
    with ProcessPoolExecutor(6) as pool:
        change = dict(zip(pairs, pool.map(differ, [picture(run, a) for run, a, _ in pairs.values()],
                                          [picture(run, b) for run, _, b in pairs.values()])))
    noise = {k: change.pop(k) for k in ("front", "back")}

    def around(name):
        """The longest frame while the pool changed and half a second after.
        A cut starts at once. A return comes after ten calm seconds."""
        steps = [rows[n] for n in order if n.startswith(name + "-")]
        swap = next(r["pool"]["resizedFrame"] for r in steps if r["pool"]["resizes"] > steps[0]["pool"]["resizes"])
        return longest(rows, steps[0]["frames"] if name.startswith("cut") else swap - 5, swap + 30)
    slow = {k: [around(k + n) for n in "012"] for k in ("cut", "raise")}
    # Nothing happens in the calm seconds.
    calm = [rows[f"raise{n}-01"]["frames"] for n in "012"]
    quiet = [longest(rows, at, at + 45) for at in calm]
    print("same view twice", noise, "\nafter a change", change, "\nlongest work of a frame", slow, "without a change", quiet, flush=True)

    begin = rows["start"]["pool"]
    # A page or two hold detail finer than this view asks for.
    assert begin["used"] > .98 * whole and begin["resizes"] == 0 and begin["errorScale"] == 1, begin
    for name, pool in (("cut0-02", one), ("cut", one), ("cut-back", one), ("cut1-02", one), ("cut2-02", one), ("tight-05", few), ("coarse", few)):
        p = rows[name]["pool"]
        assert abs(p["limit"] / MIB - pool) < 1 and p["used"] <= p["limit"], (name, p)
        # The pool holds its budget and room for one page more.
        assert not p["resizing"] and p["allocated"] < p["limit"] + spare, (name, p)
    for name in ("raise0-12", "raised", "raise1-12", "raise2-12", "raise3-12", "again"):
        p = rows[name]["pool"]
        assert p["allocated"] == begin["allocated"] and not p["resizing"], (name, p)
    assert [rows[n]["pool"]["resizes"] for n in ("cut", "raised", "raise1-12", "raise2-12", "coarse", "again")] == [1, 2, 4, 6, 7, 8]
    # A pool with room for what is on screen shows all of it.
    for name in ("cut", "cut-back", "raised", "raised-back", "again"):
        assert rows[name]["pool"]["errorScale"] == 1 and rows[name]["cut"]["latest"]["pageMisses"] == 0, (name, rows[name])
        limit = max(n[0] for n in noise.values())
        assert change[name][0] < limit + .5 and change[name][1] < .001, (name, change[name], noise)
    # Coarser, and closed.
    assert rows["coarse"]["pool"]["errorScale"] > 1 and change["coarse"][1] < .02, (rows["coarse"]["pool"], change["coarse"])
    # Two of three, for a busy machine can stall any single frame.
    assert all(sorted(s)[1] < max(50, 1.25 * sorted(quiet)[1]) for s in slow.values()), (slow, quiet)
    print("Geometry pool passed:", out)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--size", default="1280x720")
    parser.add_argument("--density", type=int, default=124, help="columns of each sheet's halves")
    parser.add_argument("--prepare", action="store_true", help="author the scene and stop")
    args = parser.parse_args()
    with workplace(args.out, "geometry-pool-", keep=args.prepare) as out:
        check(args, out)


if __name__ == "__main__":
    main()
