"""Author a city of dense offices, to measure how long a large scene takes to prepare.

40 offices of about 273,000 triangles each, all different, stand in 13,450 entities with 630 lamps.
With clusters that makes about 19,750 pages of geometry. Every wall has hard edges and every window
a colour of its own, as in docs/packed-geometry.md. `--change` builds one office anew.
Without --out it makes a small city and checks that a build after a change has the same files as one from nothing.

  python3 tests/e2e/large_scene.py
  python3 tests/e2e/large_scene.py --out target/city [--offices 40] [--entities 13450]
  python3 tests/e2e/large_scene.py --out target/city --change 7
"""
import argparse
from array import array
from concurrent.futures import ProcessPoolExecutor
import hashlib
import json
from pathlib import Path
import random
import shutil
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, deep, root, workplace


def office(path, seed, triangles=273_000):
    """Four walls of windows, each set back in its frame and with a sill. Two vertices to a triangle."""
    rng = random.Random(seed)
    bays = rng.randint(29, 36)
    floors = round(triangles/28/4/bays)
    wide, high = bays*1.5, floors*3.
    points, normals, uv, colors, ids = array("f"), array("f"), array("f"), array("B"), array("I")

    def quad(corners, normal, color, turn):
        first = len(points)//3
        for (u, v, d) in corners:
            x, z = u-wide/2, wide/2+d
            points.extend((x*turn[0]+z*turn[1], v, z*turn[0]-x*turn[1]))
            uv.extend((u/3, v/3))
            colors.extend(color)
        n = (normal[0]*turn[0]+normal[2]*turn[1], normal[1], normal[2]*turn[0]-normal[0]*turn[1])
        normals.extend(n*4)
        ids.extend((first, first+1, first+2, first, first+2, first+3))

    for turn in [(1, 0), (0, 1), (-1, 0), (0, -1)]:
        for floor in range(floors):
            for bay in range(bays):
                x0, x1, y0, y1 = bay*1.5, bay*1.5+1.5, floor*3., floor*3.+3
                a, b = x0+rng.uniform(.12, .3), x1-rng.uniform(.12, .3)
                c, d = y0+rng.uniform(.5, .9), y1-rng.uniform(.2, .5)
                back, out = -rng.uniform(.08, .4), rng.uniform(.05, .2)
                shade = rng.randint(140, 220)
                wall, glass = (shade, shade-rng.randint(0, 20), shade-rng.randint(10, 40), 255), (40, rng.randint(50, 90), rng.randint(80, 130), 255)
                front = (0, 0, 1)
                quad([(x0, y0, 0), (x1, y0, 0), (b, c, 0), (a, c, 0)], front, wall, turn)
                quad([(x1, y0, 0), (x1, y1, 0), (b, d, 0), (b, c, 0)], front, wall, turn)
                quad([(x1, y1, 0), (x0, y1, 0), (a, d, 0), (b, d, 0)], front, wall, turn)
                quad([(x0, y1, 0), (x0, y0, 0), (a, c, 0), (a, d, 0)], front, wall, turn)
                quad([(a, c, 0), (b, c, 0), (b, c, back), (a, c, back)], (0, 1, 0), wall, turn)
                quad([(b, c, 0), (b, d, 0), (b, d, back), (b, c, back)], (-1, 0, 0), wall, turn)
                quad([(b, d, 0), (a, d, 0), (a, d, back), (b, d, back)], (0, -1, 0), wall, turn)
                quad([(a, d, 0), (a, c, 0), (a, c, back), (a, d, back)], (1, 0, 0), wall, turn)
                quad([(a, c, back), (b, c, back), (b, d, back), (a, d, back)], front, glass, turn)
                low = c-.12
                quad([(a, low, out), (b, low, out), (b, c, out), (a, c, out)], front, wall, turn)
                quad([(a, c, out), (b, c, out), (b, c, 0), (a, c, 0)], (0, 1, 0), wall, turn)
                quad([(a, low, 0), (b, low, 0), (b, low, out), (a, low, out)], (0, -1, 0), wall, turn)
                quad([(b, low, out), (b, low, 0), (b, c, 0), (b, c, out)], (1, 0, 0), wall, turn)
                quad([(a, low, 0), (a, low, out), (a, c, out), (a, c, 0)], (-1, 0, 0), wall, turn)

    count = len(points)//3
    data, views, accessors = bytearray(), [], []
    for (raw, component, kind, more) in [
            (points, 5126, "VEC3", dict(min=[min(points[k::3]) for k in range(3)], max=[max(points[k::3]) for k in range(3)])),
            (normals, 5126, "VEC3", {}), (uv, 5126, "VEC2", {}),
            (colors, 5121, "VEC4", dict(normalized=True)), (ids, 5125, "SCALAR", {})]:
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=raw.itemsize*len(raw)))
        accessors.append(dict(bufferView=len(views)-1, componentType=component, count=len(ids) if raw is ids else count, type=kind, **more))
        data.extend(raw.tobytes())
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=[dict(material=0, indices=4, attributes=dict(POSITION=0, NORMAL=1, TEXCOORD_0=2, COLOR_0=3))])],
                 materials=[dict(name="wall", pbrMetallicRoughness=dict(metallicFactor=.1, roughnessFactor=.6))],
                 bufferViews=views, accessors=accessors, buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" "*(-len(blob) % 4)
    Path(path).write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28+len(blob)+len(data), len(blob), b"JSON")
                           + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)
    return len(ids)//3


def imported(c, base, k, key):
    return c("asset.import", base=base, id=f"office{k}", path=f"assets/office{k}.glb", author="Engine test",
             license="Original generated fixture", distribute=True, requestKey=key,
             settings=dict(visual=True, triangles=500000, clustered=True))["revision"]


def city(offices, entities):
    """Streets of offices, with a lamp or a small block on every free place."""
    rng = random.Random(5)
    lamps = entities*630//13450
    for k in range(entities-3):
        x, z = 60*(k % 20-9.5), -60*(k//20)
        if k < offices*8:
            yield dict(op="create", id=f"office-{k}", at=[x, 0, z], components={"Visual": dict(kind="model", asset=f"office{k % offices}")})
            continue
        at = [rng.uniform(-600, 600), rng.uniform(.2, 4), rng.uniform(-1000, 30)]
        if k < offices*8+lamps:
            yield dict(op="create", id=f"lamp-{k}", at=at, components={"Light": dict(color="#ffd9a0", lumens=1800, radius=14)})
        else:
            size = [round(rng.uniform(.2, 2), 2) for _ in range(3)]
            yield dict(op="create", id=f"block-{k}", at=at, components={"Visual": dict(kind="box", size=size, color="#6f7a86", roughness=.7)})


def make(engine, out, offices, entities):
    c = Client(engine, out/"state")
    project = out/"project"
    start = time.monotonic()
    c("project.create", path=str(project), template="blank", requestKey="create")
    opened = c("session.open", project=str(project), requestKey="open")
    c.session = opened["session"]
    (project/"assets").mkdir(exist_ok=True)
    with ProcessPoolExecutor(min(8, offices)) as pool:
        triangles = sum(pool.map(office, [str(project/f"assets/office{k}.glb") for k in range(offices)], range(offices)))
    revision = opened["revision"]
    for k in range(offices):
        revision = imported(c, revision, k, f"import-{k}")
    ops = [dict(op="game.set", field="budgets", value=dict(target="native")),
           dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 30, 80])),
           dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 40, -200], fov=55)),
           *city(offices, entities)]
    for k in range(0, len(ops), 1000):
        revision = c("scene.patch", base=revision, ops=ops[k:k+1000], requestKey=f"scene-{k}")["revision"]
    return dict(session=c.session, revision=revision, offices=offices, triangles=triangles, changes=0,
                seconds=round(time.monotonic()-start))


def change(engine, out, state, k, **size):
    """Build office `k` anew."""
    c = Client(engine, out/"state")
    c.session = state["session"]
    state["changes"] += 1
    office(out/f"project/assets/office{k}.glb", 1000*state["changes"]+k, **size)
    state["revision"] = imported(c, state["revision"], k, f"change-{state['changes']}")


def build(engine, out, state, key):
    """Build the city. Returns the result, and the digest of every file of the build."""
    c = Client(engine, out/"state")
    c.session = state["session"]
    result = await_build(c, c("build.create", revision=state["revision"], requestKey=key))["result"]
    folder = deep(out/"project/.engine/builds")
    [place] = [f.parent for f in folder.glob("*/manifest.json") if json.loads(f.read_text())["build"] == result["build"]]
    files = {f.relative_to(place).as_posix(): hashlib.sha256(f.read_bytes()).hexdigest() for f in place.rglob("*") if f.is_file()}
    return result, files


def check(engine, offices, entities):
    """A build that takes most from the last one has the same files as one from nothing."""
    with workplace(None, "large-scene-") as out:
        state = make(engine, out, offices, entities)
        pages = lambda files: {(name.split("/")[-1], digest) for name, digest in files.items() if "/scenery/" in name and not name.endswith("/foundation.mesh")}
        # What stays loaded of each office is a file of its own.
        resident = lambda files: {name.split("/")[-1]: digest for name, digest in files.items() if "/scenery/foundation" in name and name.endswith(".mesh")}
        first = build(engine, out, state, "first")[1]
        before, stays = pages(first), resident(first)
        assert len(stays) == offices+1, stays
        # The first model needs more pages than before, and those after it keep theirs.
        change(engine, out, state, 0, triangles=300_000)
        result, files = build(engine, out, state, "after-change")
        taken = result["reuse"]["linkedFiles"]
        now = resident(files)
        assert len(now) == offices+1 and len(now.items() & stays.items()) == offices, (stays, now)
        assert 0 < taken < result["files"], result["reuse"]
        kept = len(before & pages(files))
        assert taken >= kept > (offices-1)/offices*.9*len(before), (kept, len(before), result["reuse"])
        for folder in ["builds", "cook-parts"]:
            shutil.rmtree(deep(out/"project/.engine"/folder))
        result, whole = build(engine, out, state, "from-nothing")
        assert result["reuse"]["linkedFiles"] == 0, result["reuse"]
        assert files == whole, sorted(name for name in files.keys() | whole.keys() if files.get(name) != whole.get(name))[:20]
        print(json.dumps(dict(files=len(files), taken=taken, pages=len(before), kept=kept)))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=Path, help="make a city here to measure with, instead of the check")
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    parser.add_argument("--offices", type=int)
    parser.add_argument("--entities", type=int)
    parser.add_argument("--change", type=int, help="build this office of the city anew instead")
    args = parser.parse_args()
    engine = args.engine.resolve()
    if args.out is None:
        check(engine, args.offices or 3, args.entities or 200)
        return
    out = args.out.resolve()
    note = out/"city.json"
    if args.change is None:
        out.mkdir(parents=True, exist_ok=True)
        state = make(engine, out, args.offices or 40, args.entities or 13450)
    else:
        state = json.loads(note.read_text())
        change(engine, out, state, args.change % state["offices"])
    note.write_text(json.dumps(state))
    print(json.dumps(state))


if __name__ == "__main__":
    main()
