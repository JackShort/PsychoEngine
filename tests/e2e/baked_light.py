"""scene.bake: the light of a level followed once and shown from then on.

A room with an open door is drawn live, with its baked light and path-traced
through the same cameras. The baked picture has to come near the traced one and
nearer than the live one. Then what a change does: the level goes back to the
live light and says why, the old scene takes its bake back, and a bake that was
stopped carries on.

Needs scripts/native.sh and the engine. Takes about two minutes. With --web a
browser draws the baked room too, with the player from scripts/wasm.sh. Browsers
refuse shaders that the native player accepts. Look at the pictures in the
output folder too.
"""
import argparse
import json
import math
from pathlib import Path
import shutil
import struct
import sys
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, with_libraries, workplace  # noqa: E402
from output_switch import png as read_png  # noqa: E402

FIXTURE = root / "tests/fixtures/baked-light.venom"
SIZE = [320, 180]
VIEWS = dict(
    inside=dict(eye=[0, 1.7, 2.7], target=[0, 1.1, -3], fov=75),
    corner=dict(eye=[2.6, 1.9, -2.6], target=[-2.2, .8, 1.6], fov=75),
    table=dict(eye=[-.6, 1.5, .8], target=[1.2, .5, -1.4], fov=60))


RIBS = dict(eye=[-1.9, 1.35, 1.9], target=[-3, 1.35, 1.9], fov=50)
# Polished metal shows what the reflection volume of the room holds.
PLATE = dict(eye=[1.4, 1.7, .3], target=[3, 1.5, -.6], fov=40)


def ribs(path):
    """A panel of one square metre with eight ribs across, by its normal map alone."""
    def image(n, texel):
        rows = b"".join(b"\0" + b"".join(bytes(texel(x, y)) for x in range(n)) for y in range(n))
        def chunk(kind, data): return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
        return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    def normal(_, y):
        a = .6 * math.sin(2 * math.pi * 8 * (y + .5) / 256)
        return [128, round(127.5 + 127.5 * math.sin(a)), round(127.5 + 127.5 * math.cos(a))]
    corners = [(-.5, -.5), (.5, -.5), (.5, .5), (-.5, .5)]
    floats = [v for x, y in corners for v in (x, y, 0)] + [0, 0, 1] * 4 + [v for x, y in corners for v in (x + .5, .5 - y)]
    views = [struct.pack("<32f", *floats), struct.pack("<6H", 0, 1, 2, 0, 2, 3) + b"\0" * 4, image(256, normal)]
    views[2] += b"\0" * (-len(views[2]) % 4)
    at = [0, len(views[0]), len(views[0]) + len(views[1])]
    accessor = lambda view, offset, count, kind, **more: dict(bufferView=view, byteOffset=offset, componentType=more.pop("component", 5126), count=count, type=kind, **more)
    doc = dict(
        asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
        meshes=[dict(primitives=[dict(attributes=dict(POSITION=0, NORMAL=1, TEXCOORD_0=2), indices=3, material=0)])],
        materials=[dict(name="ribs", pbrMetallicRoughness=dict(baseColorFactor=[.7, .7, .7, 1], metallicFactor=0, roughnessFactor=1), normalTexture=dict(index=0))],
        textures=[dict(source=0)], images=[dict(bufferView=2, mimeType="image/png")],
        accessors=[accessor(0, 0, 4, "VEC3", min=[-.5, -.5, 0], max=[.5, .5, 0]), accessor(0, 48, 4, "VEC3"), accessor(0, 96, 4, "VEC2"),
                   accessor(1, 0, 6, "SCALAR", component=5123)],
        bufferViews=[dict(buffer=0, byteOffset=o, byteLength=len(v)) for o, v in zip(at, views)], buffers=[dict(byteLength=sum(map(len, views)))])
    text = json.dumps(doc).encode()
    text += b" " * (-len(text) % 4)
    data = b"".join(views)
    path.write_bytes(struct.pack("<4sII", b"glTF", 2, 28 + len(text) + len(data)) + struct.pack("<I4s", len(text), b"JSON") + text
                     + struct.pack("<I4s", len(data), b"BIN\0") + data)


class Room:
    def __init__(self, engine, out):
        self.out = out
        self.client = c = Client(engine, out / "state")
        folder = out / "project"
        c("project.create", template="blank", id="baked-light", path=str(folder), requestKey="project")
        c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]
        (folder / "assets").mkdir(exist_ok=True)
        ribs(folder / "assets/ribs.glb")
        c("asset.import", id="ribs", path=str(folder / "assets/ribs.glb"), base=c("session.attach")["revision"], settings=dict(visual=True),
          license="Original engine test data", author="Engine fixtures", distribute=True, requestKey="ribs")
        source = with_libraries(FIXTURE)
        given = dict(
            gameplay=(
                "@deterministic\n"
                "pub fn step(_state: str, input: str) -> Result<str, str> {\n"
                "    let ci = std.json.Cursor.new(input)\n"
                '    let ticks = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n'
                '    .Ok("{\\"state\\":{\\"ticks\\":${ticks}}}")\n'
                "}\n"
            ),
            modules={},
            data={},
        )
        self.revision = c("script.run", source=source, input=given, requestKey="assemble")["result"]["revision"]
        self.count = 0

    def key(self, name):
        self.count += 1
        return f"{name}-{self.count}"

    def look(self, name, trace=None, backend="native", views=None):
        """The pictures of all views, or of those named."""
        c = self.client
        ask = dict(revision=self.revision, backend=backend, tick=0, resolution=SIZE, warmup=48, requestKey=self.key("shot"))
        if trace:
            ask["pathTrace"] = trace
        out = {}
        for view, camera in {**VIEWS, "ribs": RIBS, "plate": PLATE}.items():
            if views and view not in views:
                continue
            shot = c("render.capture", **{**ask, "camera": camera, "requestKey": self.key("shot")})
            file = next(p for p in self.out.rglob(f"*{shot['image']['digest']}*") if p.is_file())
            shutil.copy(file, self.out / f"{name}-{view}.png")
            out[view] = read_png(self.out / f"{name}-{view}.png")
        return out

    def edit(self, *ops):
        self.revision = self.client("scene.patch", base=self.revision, ops=list(ops), requestKey=self.key("edit"))["revision"]

    def bake(self, **ask):
        done = self.client("scene.bake", base=self.revision, requestKey=self.key("bake"), **ask)
        self.revision = done.get("revision", self.revision)
        return done

    def state(self):
        rows = self.client("scene.bakes", revision=self.revision)["bakes"]
        assert len(rows) == 1, rows
        return rows[0]


def apart(a, b):
    """The mean difference of two pictures in steps of 255."""
    (w, h, n, one), (w2, h2, n2, two) = a, b
    assert (w, h) == (w2, h2)
    total = sum(abs(one[y][x * n + k] - two[y][x * n2 + k]) for y in range(h) for x in range(w) for k in range(3))
    return total / (w * h * 3)


def pictures(room):
    live, traced = room.look("live"), room.look("traced", dict(samples=512, bounces=8, denoise=True))
    done = room.bake(samples=256)
    print("  ", json.dumps({k: v for k, v in done.items() if k != "revision"}))
    assert done["state"] == "baked" and done["parts"] > 12, done
    # The answer shows where the light is worst, in a picture.
    assert done["worst"]["views"] > 4 and 0 < done["worst"]["mean"] < 6 and Path(done["previews"][0]).is_file(), done["worst"]
    left = {name: row["why"] for row in done["left"] for name in row["entities"]}
    assert set(left) == {"window", "ball"}, left
    # A probe every half metre for what moves, few of them stuck in walls.
    assert max(done["probes"]["spacing"]) <= .5 and done["probes"]["inside"] * 3 < done["probes"]["count"], done["probes"]
    baked = room.look("baked")
    for view in VIEWS:
        a, b = apart(live[view], traced[view]), apart(baked[view], traced[view])
        print(f"   {view}: live {a:.2f}, baked {b:.2f} from the traced picture")
        assert b < 3 and b < a * .6, (view, a, b)
    a, b = apart(live["plate"], traced["plate"]), apart(baked["plate"], traced["plate"])
    print(f"   plate: live {a:.2f}, baked {b:.2f} from the traced picture")
    # Rays find most of what it mirrors either way. What is left is the lamp,
    # whose highlight is wider than its traced image.
    assert done["reflections"]["volumes"] == 1 and b < 6 and b < a, (a, b)
    relief(live, baked, traced)
    assert room.state()["holds"], room.state()
    again = room.bake()
    assert again["state"] == "unchanged", again
    return live, baked


def relief(live, baked, traced):
    """The ribs of the panel, which only its normal map knows, along a column of the picture."""
    def column(picture):
        w, h, n, rows = picture
        lines = [sum(rows[y][x * n + k] for x in range(w // 2 - 12, w // 2 + 12) for k in range(3)) / 72 for y in range(h // 3, h * 2 // 3)]
        smooth = [sum(lines[max(0, i - 12):i + 13]) / len(lines[max(0, i - 12):i + 13]) for i in range(len(lines))]
        return [a - b for a, b in zip(lines, smooth)]
    a, b = column(baked["ribs"]), column(traced["ribs"])
    size = lambda v: math.sqrt(sum(x * x for x in v) / len(v))
    alike = sum(x * y for x, y in zip(a, b)) / len(a) / max(size(a) * size(b), 1e-9)
    print(f"   ribs: {size(a):.2f} steps deep, traced {size(b):.2f}, live {size(column(live['ribs'])):.2f}, alike {alike:.3f}")
    assert size(b) > 1 and .7 < size(a) / size(b) < 1.4 and alike > .85, (size(a), size(b), alike)


def changes(room, live, baked):
    first = room.revision
    room.edit(dict(op="set", entity="stool_0", component="Transform", field="translation", value=[-.6, .1, .4]))
    state = room.state()
    assert not state["holds"] and state["changed"] == ["entity stool_0"], state
    moved = room.look("moved")
    print(f"   after a change: {apart(moved['corner'], live['corner']):.2f} from live, {apart(moved['corner'], baked['corner']):.2f} from baked")
    room.edit(dict(op="set", entity="stool_0", component="Transform", field="translation", value=[.2, .1, -.4]))
    assert room.revision != first and room.state()["holds"], room.state()
    back = room.look("back")
    for view in VIEWS:
        assert apart(back[view], baked[view]) < .5, (view, apart(back[view], baked[view]))
    # What only the picture or the game sees is no reason to bake again.
    room.edit(dict(op="game.set", field="description", value="The same room."))
    assert room.state()["holds"], room.state()


def web(room, baked):
    # The first build with a new web player compresses it, which can take
    # longer than a capture waits.
    job = room.client("build.create", revision=room.revision, requestKey="web-build")["id"]
    end = time.time() + 900
    while (state := room.client("job.status", job=job))["state"] in ("queued", "running"):
        assert time.time() < end, state
        time.sleep(.5)
    assert state["state"] == "succeeded", state
    for view in ("corner", "plate"):
        off = apart(room.look("web", backend="browser", views=[view])[view], baked[view])
        print(f"   {view}: the browser is {off:.2f} from the native player")
        assert off < 1, (view, off)


def partly(room):
    """A stool moves, and only parts that it gave or took light are traced."""
    room.edit(dict(op="set", entity="stool_0", component="Transform", field="translation", value=[-.6, .1, .4]))
    done = room.bake()
    print("   baked again:", json.dumps({k: done.get(k) for k in ("kept", "parts", "traced", "texels", "seconds", "traceSeconds", "worst")}))
    assert 0 < done["kept"] < done["parts"] and done["traced"] * 2 < done["texels"] and room.state()["holds"], done
    traced, baked = room.look("traced-moved", dict(samples=512, bounces=8, denoise=True)), room.look("baked-moved")
    for view in VIEWS:
        off = apart(baked[view], traced[view])
        print(f"   {view}: {off:.2f} from the traced picture")
        assert off < 3, (view, off)


def stopped(room):
    c = room.client
    ask = dict(base=room.revision, samples=2048, texelsPerMeter=10, background=True)
    job = c("scene.bake", **ask, requestKey="long")["id"]
    end = time.time() + 90
    while True:
        state = c("job.status", job=job)
        progress = state.get("progress") or {}
        if (progress.get("completed") or 0) >= 3000 and progress.get("phase") == "bake":
            break
        assert state["state"] in ("queued", "running") and time.time() < end, state
        time.sleep(.3)
    c("job.cancel", job=job, requestKey="stop")
    while (state := c("job.status", job=job))["state"] in ("queued", "running"):
        time.sleep(.3)
    assert state["state"] == "cancelled", state
    job = c("scene.bake", **ask, requestKey="on")["id"]
    end = time.time() + 240
    while (state := c("job.status", job=job))["state"] in ("queued", "running"):
        assert time.time() < end, state
        time.sleep(.5)
    assert state["state"] == "succeeded", state
    done = state["result"]
    print("   carried on:", json.dumps({k: done.get(k) for k in ("carried", "parts", "seconds", "noise")}))
    assert done["state"] == "baked" and 0 < done["carried"] < done["parts"], done
    room.revision = done["revision"]
    assert room.state()["holds"], room.state()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--engine", type=Path, default=root / "target/release/engine")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--web", action="store_true", help="draw the baked room in a browser too")
    a = ap.parse_args()
    with workplace(a.out, "baked-light-") as out:
        room = Room(a.engine, out)
        print("pictures")
        live, baked = pictures(room)
        if a.web:
            print("web")
            web(room, baked)
        print("changes")
        changes(room, live, baked)
        print("a part of it")
        partly(room)
        print("stop and carry on")
        stopped(room)
        room.client("session.close", requestKey="close")


if __name__ == "__main__":
    main()
