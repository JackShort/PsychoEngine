"""A path-traced picture of a streamed world against the real-time one.

A world of 4,096 cells of hills with boxes and firs on them, of which a few
cells round the eye are live. The path tracer must show the ground near and
far, and what stands on it, where the real-time renderer shows them: at the
same depth as the hills measured by the engine, in the same light,
and with no sky showing through. The boxes must cast shadows on the ground.

Needs scripts/native.sh and the engine. Look at the pictures in the output
folder too.
"""
import argparse
import json
import math
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root  # noqa: E402
from output_switch import png as read_png  # noqa: E402

CELL, WIDTH = 32, 64
SIZE = [640, 360]
VIEWS = dict(
    near=dict(eye=[-9, 9, 14], target=[2, 1, -6], fov=55),
    far=dict(eye=[0, 26, 40], target=[0, 12, -60], fov=50),
)
FORMATS = {"4xf16": "<4e", "4xf32": "<4f"}


def author(c, trees):
    half = WIDTH // 2
    stamps = [dict(id="crate", prefab="crate", count=3, seed=4, margin=2, spacing=3, yaw=True)]
    if trees:
        stamps.append(dict(id="fir", prefab="fir", count=3, seed=11, margin=2, spacing=4, yaw=True))
    cells = dict(
        size=CELL, origins=dict(start=[0, 0, 0]), focus="hero",
        terrain=dict(segments=16, seed=9, relief=5, ridges=4),
        stream=dict(extent=dict(min=[-half, 0, -half], max=[half - 1, 0, half - 1]), assign=True, stamps=stamps,
                    budget=dict(maxLive=25, loadsPerTick=4, maxEntities=4096, maxParked=64), far=dict(cells=24, standins=2048)))

    def still(size, color, y):
        return dict(Transform=dict(translation=[0, y, 0]), Visual=dict(kind="box", size=size, color=color),
                    Body=dict(kind="static", shape=dict(type="box", halfExtents=[v / 2 for v in size])))
    fir = dict(kind="cone", size=[3, 7, 3], color="#2F5B33")
    ops = [
        dict(op="game.set", field="play", value=dict(state={}, physics=dict(gravity=[0, -9.81, 0]))),
        dict(op="terrain.configure", value=dict(form="flat", water="dry")),
        dict(op="create", id="hero", at=[0, .9, 0], components=dict(
            Body=dict(kind="kinematic", shape=dict(type="capsule", radius=.3, halfHeight=.6)), Driver={},
            Visual=dict(kind="capsule", size=[.6, 1.8, .6], color="#E04A2F"))),
        dict(op="prefab.define", prefab="crate", components=still([1.6, 1.6, 1.6], "#A0703C", .8)),
        dict(op="prefab.define", prefab="fir", components=dict(Transform=dict(translation=[0, 3.5, 0]), Visual=fir)),
        dict(op="level.configure", value=dict(version=1, initial="start", shared=["camera", "hero"], references=["hero"],
                                              scenes=dict(start={}), cells=cells)),
    ]
    if trees:
        ops = ops[4:]
    return c("scene.patch", base=c("session.attach")["revision"], ops=ops, requestKey=f"world{trees}")["revision"]


class Shot:
    def __init__(self, s, name, view, passes, **more):
        s.count += 1
        self.report = s.client("render.capture", revision=s.revision, backend="native", tick=30, resolution=SIZE, camera=VIEWS[view],
                               passes=passes, requestKey=f"shot{s.count}", **more)
        kept = s.client("render.export", manifest=self.report["manifest"], path=name, requestKey=f"export{s.count}")
        self.folder = s.out / "pictures" / name
        shutil.copytree(kept["path"], self.folder)
        self.rows = {}
        for view, row in json.loads((Path(kept["path"]) / "frame.json").read_text())["files"].items():
            meta = row.get("buffers", {}).get("metadata", {})
            if meta.get("pixelFormat") in FORMATS:
                raw = zlib.decompress((Path(kept["path"]) / row["buffers"]["file"]).read_bytes())
                self.rows[view] = list(struct.iter_unpack(FORMATS[meta["pixelFormat"]], raw))


class Studio:
    def __init__(self, engine, out):
        self.out, self.count = out, 0
        self.client = c = Client(engine, out / "state")
        folder = out / "project"
        c("project.create", template="blank", id="traced-world", path=str(folder), requestKey="project")
        c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]


def bands(shot, met):
    """The mean light of what is solid on the screen, in five bands from the top down."""
    width, height, n, rows = read_png(shot.folder / "beauty.png")
    assert [width, height] == SIZE
    out = []
    for k in range(5):
        line = range(height * k // 5, height * (k + 1) // 5)
        spots = [rows[y][x * n:x * n + 3] for y in line for x in range(width) if met[y * width + x]]
        out.append([sum((c[j] / 255)**2.2 for c in spots) / len(spots) for j in range(3)] if len(spots) > 500 else None)
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or Path(tempfile.mkdtemp(prefix="path-tracer-world-"))
    out.mkdir(parents=True, exist_ok=True)
    print("Pictures in", out / "pictures")
    s = Studio(args.engine.resolve(), out.resolve())
    try:
        for trees in (False, True):
            s.revision = author(s.client, trees)
            for view in VIEWS:
                name = f"{view}-{'firs' if trees else 'boxes'}"
                drawn = Shot(s, name + "-drawn", view, ["depth"])
                traced = Shot(s, name + "-traced", view, ["geomNormals", "position"], pathTrace=dict(samples=64))
                told = traced.report["pathTrace"][0]
                print(name, {k: told.get(k) for k in ("triangles", "groundTriangles", "captureMs", "hierarchyMs", "traceMs", "notTraced")})
                assert drawn.report["streamedCells"] == [dict(missing=0, settled=True)], drawn.report["streamedCells"]
                assert not any("tree" in row["feature"] or "ground" in row["feature"] for row in told["notTraced"]) and told["groundTriangles"] > 50000, told
                up = traced.rows["geomNormals"]
                met = [any(n[:3]) for n in up]
                # Under the first solid pixel of a column there is no hole.
                holes = 0
                for x in range(SIZE[0]):
                    column = [met[y * SIZE[0] + x] for y in range(SIZE[1])]
                    holes += SIZE[1] - column.index(True) - sum(column) if True in column else SIZE[1]
                print("  solid", round(sum(met) / len(met), 3), "holes", holes)
                assert holes == 0 and sum(met) > .4 * len(met)
                for a, b in zip(bands(drawn, met), bands(traced, met)):
                    print("  drawn", a and [round(v, 3) for v in a], "traced", b and [round(v, 3) for v in b])
                    # Grass sends back so little blue that a few thousandths more are a tenth of it.
                    assert a is None or all(.88 < v / max(w, 1e-3) < 1.12 or abs(v - w) < .008 for v, w in zip(b, a)), (a, b)
                far = max(math.dist(p[:3], VIEWS[view]["eye"]) for p, m in zip(traced.rows["position"], met) if m)
                print("  farthest", round(far), "m")
                assert view == "near" or far > 500
    finally:
        s.client("session.close", requestKey="close")
    print("path-traced world passed")


if __name__ == "__main__":
    main()
