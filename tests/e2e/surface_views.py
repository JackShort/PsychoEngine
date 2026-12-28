"""Views of a mesh that has every fault on purpose, from both renderers.

Six square panels stand in a row and look at the camera. One is sound. The
others have a triangle turned over, mirrored texture coordinates, stretched
ones, a wrong tangent sign and one bent normal. Every view is read back as
numbers and held against what the panel was made with, in the real-time
renderer and in the path tracer, and the two against each other. Then the
parts of the traced light must add up to the picture.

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

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root  # noqa: E402

PANELS = ["sound", "turned", "mirrored", "stretched", "sign", "bent"]
CELLS, STEP = 4, 1.2
SIZE = [960, 240]
AT = [0, 2, 200]
VIEW = dict(eye=[0, 2.5, 206], target=[0, 2.5, 200], fov=16)
ROUGH, METAL, BASE = .35, .6, [.5, .25, .1]
BEND = math.radians(60)
SURFACE = ["normals", "geomNormals", "tangents", "bitangents", "tangentSign", "uv", "uvChecker", "backfaces", "position",
           "albedo", "roughness", "metallic", "ao", "matcap", "depth", "ids", "materialIds"]


def left(panel):
    return (panel - (len(PANELS) - 1) / 2) * STEP - .5


def mesh(path):
    """The six panels as one glTF binary, each a grid of four by four squares."""
    points, normals, tangents, coords, faces = [], [], [], [], []
    for p, name in enumerate(PANELS):
        first = len(points)
        for j in range(CELLS + 1):
            for i in range(CELLS + 1):
                x, y = i / CELLS, j / CELLS
                points.append((left(p) + x, y, 0))
                bent = name == "bent" and i == j == CELLS // 2
                normals.append((math.sin(BEND), 0, math.cos(BEND)) if bent else (0, 0, 1))
                flip = name == "mirrored"
                tangents.append((-1 if flip else 1, 0, 0, -1 if flip or name == "sign" else 1))
                coords.append(((1 - x) if flip else x * 4 if name == "stretched" else x, 1 - y))
        for j in range(CELLS):
            for i in range(CELLS):
                a = first + j * (CELLS + 1) + i
                b, c, d = a + 1, a + CELLS + 2, a + CELLS + 1
                turned = name == "turned" and (i, j) == (1, 2)
                faces += [(a, c, b) if turned else (a, b, c), (a, c, d)]
    data, views, accessors = b"", [], []

    def add(rows, code, kind, **more):
        nonlocal data
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(rows) * struct.calcsize(code)))
        accessors.append(dict(bufferView=len(views) - 1, count=len(rows) * more.pop("each", 1), type=kind,
                              componentType=5125 if "I" in code else 5126, **more))
        data += b"".join(struct.pack(code, *r) for r in rows)
        return len(accessors) - 1

    low, high = ([f(p[k] for p in points) for k in range(3)] for f in (min, max))
    attributes = dict(POSITION=add(points, "<3f", "VEC3", min=low, max=high), NORMAL=add(normals, "<3f", "VEC3"),
                      TANGENT=add(tangents, "<4f", "VEC4"), TEXCOORD_0=add(coords, "<2f", "VEC2"))
    primitive = dict(attributes=attributes, indices=add(faces, "<3I", "SCALAR", each=3), material=0)
    paint = dict(baseColorFactor=[*BASE, 1], roughnessFactor=ROUGH, metallicFactor=METAL)
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
               meshes=[dict(primitives=[primitive])], materials=[dict(name="panel", pbrMetallicRoughness=paint)],
               buffers=[dict(byteLength=len(data))], bufferViews=views, accessors=accessors)
    text = json.dumps(doc).encode()
    text += b" " * (-len(text) % 4)
    path.write_bytes(struct.pack("<3I", 0x46546c67, 2, 28 + len(text) + len(data)) + struct.pack("<2I", len(text), 0x4e4f534a)
                     + text + struct.pack("<2I", len(data), 0x004e4942) + data)


FORMATS = {"4xf16": "<4e", "4xf32": "<4f", "u32,u32,f32,f32": "<2I2f"}


class Shot:
    """A capture's numbers, by name and pixel."""
    def __init__(self, s, name, passes, **more):
        s.count += 1
        self.report = s.client("render.capture", revision=s.revision, backend="native", tick=60, resolution=SIZE, camera=VIEW,
                               passes=passes, requestKey=f"shot{s.count}", **more)
        kept = s.client("render.export", manifest=self.report["manifest"], path=name, requestKey=f"export{s.count}")
        self.folder = Path(kept["path"])
        shutil.copytree(self.folder, s.out / "pictures" / name)
        about = json.loads((self.folder / "frame.json").read_text())["files"]
        self.of, self.rows = {}, {}
        for view, row in about.items():
            if "buffers" not in row:
                continue
            file, meta = row["buffers"]["file"], row["buffers"]["metadata"]
            assert [meta["width"], meta["height"]] == SIZE, meta
            if file not in self.rows:
                raw = zlib.decompress((self.folder / file).read_bytes())
                assert len(raw) == SIZE[0] * SIZE[1] * meta["stride"], (file, len(raw))
                self.rows[file] = list(struct.iter_unpack(FORMATS[meta["pixelFormat"]], raw))
            self.of[view] = file

    def at(self, view, panel, x, y):
        """The numbers where the panel has the place (x, y), from 0 to 1."""
        tall = 2 * math.tan(math.radians(VIEW["fov"]) / 2) * (VIEW["eye"][2] - AT[2])
        right = (left(PANELS.index(panel)) + x + AT[0] - VIEW["eye"][0]) / tall * SIZE[1] + SIZE[0] / 2
        down = SIZE[1] / 2 - (y + AT[1] - VIEW["eye"][1]) / tall * SIZE[1]
        return self.rows[self.of[view]][int(down) * SIZE[0] + int(right)]


def close(got, wanted, by=.01):
    assert all(abs(a - b) <= by for a, b in zip(got, wanted)), (got, wanted)


class Studio:
    def __init__(self, engine, out, exchange=False):
        self.out, self.count = out, 0
        self.client = c = Client(engine, out / "state")
        folder = out / "project"
        c("project.create", template="blank", id="surface-views", path=str(folder), requestKey="project")
        opened = c("session.open", project=str(folder), branch="main", requestKey="open")
        c.session = opened["session"]
        (folder / "assets").mkdir(exist_ok=True)
        mesh(folder / "assets/panels.glb")
        made = c("asset.import", id="panels", path="assets/panels.glb", author="Test", license="Made by this test", distribute=False,
                 settings=dict(visual=not exchange, triangles=6000), base=opened["revision"], requestKey="import")
        if exchange:
            record = made["details"]["asset"]
            assert record["format"] == "glb"
            original = folder / ".engine/blobs" / record["digest"]
            assert original.read_bytes() == (folder / "assets/panels.glb").read_bytes()
            # A copied project need only retain its original blobs. Force
            # both previews to start without the importer's model cache.
            cache = folder / ".engine/models"
            if cache.is_dir():
                cache.rename(out / "authored-cache")
            (folder / "assets/panels.glb").unlink()
        put = dict(op="create", id="panels", at=AT, components=dict(Visual=dict(kind="model", asset="panels")))
        self.revision = c("scene.patch", base=made["revision"], ops=[put], requestKey="put")["revision"]


def made_as_told(shot):
    """Each fault shows in its own view, and nowhere else."""
    away = (.1, .1)
    for p in PANELS:
        close(shot.at("roughness", p, *away), [ROUGH, METAL, 1], .005)
        close(shot.at("albedo", p, *away), BASE, .005)
        close(shot.at("geomNormals", p, .1, .1), [0, 0, 1])
        x, y = .3, .7
        u = 1 - x if p == "mirrored" else 4 * x if p == "stretched" else x
        got = shot.at("uv", p, x, y)
        close(got, [u, 1 - y], .06 if p == "stretched" else .02)
        place = shot.at("position", p, x, y)
        close(place, [left(PANELS.index(p)) + x + AT[0], y + AT[1], AT[2]], .02)
        close(shot.at("tangents", p, *away), [-1 if p == "mirrored" else 1, 0, 0])
        close(shot.at("bitangents", p, *away), [0, -1 if p == "sign" else 1, 0])
        sign, turn, stored, _ = shot.at("tangentSign", p, *away)
        assert (sign, turn, stored) == {"mirrored": (-1, -1, 1), "sign": (-1, 1, 1)}.get(p, (1, 1, 1)), (p, sign, turn, stored)
        assert shot.at("backfaces", p, .1, .1)[0] == 1, p
        assert abs(shot.at("depth", p, *away)[2] - (VIEW["eye"][2] - AT[2])) < .01
    # The lower right half of the square in column 1, row 2.
    assert shot.at("backfaces", "turned", .25 + .19, .5 + .06)[0] == 0
    assert shot.at("backfaces", "turned", .25 + .06, .5 + .19)[0] == 1
    # The view turns no normal, so the turned triangle keeps the mesh's own.
    middle = shot.at("geomNormals", "bent", .5, .5)
    assert abs(math.degrees(math.atan2(middle[0], middle[2])) - 60) < 4, middle
    long = [shot.at("uv", p, .3, .3)[2] for p in ("sound", "stretched")]
    assert abs(long[1] / long[0] - 4) < .05, long
    grey = shot.at("matcap", "sound", .3, .3)
    assert shot.at("matcap", "bent", .5, .5)[0] != grey[0], grey


def alike(a, b):
    """The two renderers tell the same about a pixel that is not on an edge."""
    kinds = a.rows[a.of["depth"]], b.rows[b.of["depth"]]
    same = [i for i, (x, y) in enumerate(zip(*kinds)) if x[1] > 64 and x[:2] == y[:2] and abs(x[2] - y[2]) < .001]
    seen = sum(k[1] > 64 for k in kinds[0])
    print(f"  {len(same)} of {seen} pixels of the panels show the same place")
    assert len(same) > .97 * seen > 0
    for view in SURFACE:
        if view in ("depth", "ids", "materialIds"):
            continue
        one, two = a.rows[a.of[view]], b.rows[b.of[view]]
        apart = sorted(max(abs(x - y) for x, y in zip(one[i][:3], two[i][:3])) for i in same)
        print(f"  {view}: apart by {apart[len(apart) // 2]:.5f} in the middle, {apart[int(len(apart) * .97)]:.5f} at 97 percent")
        assert apart[int(len(apart) * .97)] < .02, view


def sums(shot, least):
    """Straight light, light by way of others and what glows are the picture."""
    parts = [shot.rows[shot.of[k]] for k in ("direct", "indirect", "emission")]
    whole = shot.rows[shot.of["color"]]
    worst = max(abs(sum(p[i][k] for p in parts) - c[k]) / max(c[k], .001) for i, c in enumerate(whole) for k in range(3))
    means = [sum(sum(c[:3]) for c in p) / len(p) for p in parts]
    print(f"  the parts add up to the picture within {worst:.6f}, and hold {', '.join(f'{m:.4f}' for m in means)}")
    assert worst < .002 and all(m > least for m in means), (worst, means)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--exchange", action="store_true", help="retain the original GLB and discard the import cache")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or Path(tempfile.mkdtemp(prefix="surface-views-"))
    out.mkdir(parents=True, exist_ok=True)
    print("Pictures in", out / "pictures")
    s = Studio(args.engine.resolve(), out.resolve(), args.exchange)
    try:
        print("real-time")
        drawn = Shot(s, "drawn", SURFACE)
        made_as_told(drawn)
        print("traced")
        traced = Shot(s, "traced", SURFACE, pathTrace=dict(samples=4))
        made_as_told(traced)
        alike(drawn, traced)
        print("light")
        sums(Shot(s, "light", ["color", "direct", "indirect", "emission"], pathTrace=dict(samples=32, clamp=2)), 1e-4)
        if args.exchange:
            assert not (out / "project/.engine/models").exists(), "a preview wrote into the project's import cache"
    finally:
        s.client("session.close", requestKey="close")
    print("surface views passed")


if __name__ == "__main__":
    main()
