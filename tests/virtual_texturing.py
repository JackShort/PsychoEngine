"""Author a scene with two 4096-texel materials and test virtual texturing in WebGPU.

The grid material has one-texel lines every 16 texels and a hue per 64-texel
cell, so it carries detail the 512 array cannot hold and a misplaced tile
shows as a wrong hue. The smooth material is a periodic gradient with a
gently rolling normal map and no edges at all, so any seam at a tile border
stands out against the array.
No external assets, downloads or authoring service are needed.
"""
import argparse
import json
from math import sin, cos, pi
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client, root  # noqa: E402

EDGE = 4096


def chunk(key, raw):
    return struct.pack(">I", len(raw)) + key + raw + struct.pack(">I", zlib.crc32(key + raw))


def png(rows):
    """RGB PNG from (filter, bytes) rows."""
    head = struct.pack(">IIBBBBB", EDGE, EDGE, 8, 2, 0, 0, 0)
    raw = b"".join(bytes([f]) + r for f, r in rows)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")


def grid():
    """Lines every 16 texels over a hue per 64-texel cell."""
    def cell(cx, cy):
        return (60 + cx * 37 % 160, 60 + cy * 53 % 160, 60 + (cx + cy) * 29 % 160)
    dark = bytes([18, 18, 18]) * EDGE
    rows = []
    for cy in range(EDGE // 64):
        line = bytearray(EDGE * 3)
        for x in range(EDGE):
            line[3 * x:3 * x + 3] = (18, 18, 18) if x % 16 == 0 else cell(x // 64, cy)
        line = bytes(line)
        for y in range(64):
            rows.append((0, dark if y % 16 == 0 else line))
    return png(rows)


def smooth():
    """Periodic gradients: red and blue follow x, green follows y."""
    level = lambda amp, k, t, f=sin: round(128 + amp * f(2 * pi * k * t / EDGE))
    first = bytearray(EDGE * 3)
    for x in range(EDGE):
        first[3 * x:3 * x + 3] = (level(100, 3, x), level(100, 2, 0), level(60, 5, x, cos))
    rows = [(0, bytes(first))]
    for y in range(1, EDGE):
        # The Up filter leaves only green's change along each row.
        step = (level(100, 2, y) - level(100, 2, y - 1)) & 255
        rows.append((2, bytes([0, step, 0]) * EDGE))
    return png(rows)


def bumps():
    """Tangent normals of four by four rolling bumps, periodic like the colour."""
    k = 2 * pi * 4 / EDGE
    cosx = [cos(k * x) for x in range(EDGE)]
    sinx = [sin(k * x) for x in range(EDGE)]
    blue = bytes([255]) * EDGE
    rows = []
    for y in range(EDGE):
        sy, cy = sin(k * y), cos(k * y)
        line = bytearray(EDGE * 3)
        line[0::3] = bytes(round(128 - 63 * c * sy) for c in cosx)
        line[1::3] = bytes(round(128 - 63 * s * cy) for s in sinx)
        line[2::3] = blue
        rows.append((0, bytes(line)))
    return png(rows)


def walls(path):
    data = bytearray()
    views, accessors, prims = [], [], []

    def view(raw):
        data.extend(bytes((-len(data)) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(views) - 1

    def attribute(rows, code="f"):
        count = len(rows[0])
        pack = struct.Struct("<" + str(count) + code).pack
        idx = view(b"".join(pack(*row) for row in rows))
        meta = dict(bufferView=idx, componentType=5126 if code == "f" else 5123,
                    count=len(rows), type={1: "SCALAR", 2: "VEC2", 3: "VEC3"}[count])
        if count == 3 and code == "f":
            meta.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        accessors.append(meta)
        return len(accessors) - 1

    def quad(corners, normal, material):
        uv = [(0, 1), (1, 1), (1, 0), (0, 0)]
        prims.append(dict(material=material, indices=attribute([(0,), (1,), (2,), (2,), (3,), (0,)], "H"),
                          attributes=dict(POSITION=attribute(corners), NORMAL=attribute([normal] * 4),
                                          TEXCOORD_0=attribute(uv))))

    # Two 4 m walls facing +z and a floor in front of the grid wall.
    quad([(-4.2, 0, 0), (-.2, 0, 0), (-.2, 4, 0), (-4.2, 4, 0)], (0, 0, 1), 0)
    quad([(.2, 0, 0), (4.2, 0, 0), (4.2, 4, 0), (.2, 4, 0)], (0, 0, 1), 1)
    quad([(-4.2, 0, 4.2), (-.2, 0, 4.2), (-.2, 0, .2), (-4.2, 0, .2)], (0, 1, 0), 0)
    images = [view(grid()), view(smooth()), view(bumps())]
    materials = [dict(name=name, pbrMetallicRoughness=dict(metallicFactor=0, roughnessFactor=.8,
                                                           baseColorTexture=dict(index=i)))
                 for i, name in enumerate(["grid", "smooth"])]
    materials[1]["normalTexture"] = dict(index=2)
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=prims)], materials=materials,
                 textures=[dict(source=i) for i in range(3)],
                 images=[dict(mimeType="image/png", bufferView=i) for i in images],
                 bufferViews=views, accessors=accessors, buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" " * ((-len(blob)) % 4)
    data.extend(bytes((-len(data)) % 4))
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28 + len(blob) + len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)


def build(c, stage, revision):
    job = c("build.create", revision=revision, requestKey="build")["id"]
    result = c("job.wait", job=job, timeoutMs=300000)
    assert result["state"] == "succeeded", result
    key = result["result"]["build"]
    return dict(build=key, session=c.session, app=str(stage / ".engine" / "builds" / key / ("app-" + key)))


def author(c, out, edge=EDGE, name="project"):
    stage = out / name
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    source = stage / "assets/walls.glb"
    source.parent.mkdir(exist_ok=True)
    walls(source)
    begin = time.monotonic()
    imported = c("asset.import", base=opened["revision"], id="walls", path="assets/walls.glb",
                 author="Engine test", license="Original generated fixture", distribute=True, requestKey="import",
                 settings=dict(visual=True, textureEdge=edge))
    seconds = time.monotonic() - begin
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source="function step(f){return {state:{n:f.tick}}} return {step}"),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 6])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2, 0], fov=50)),
        dict(op="create", id="walls", at=[0, 0, 0], components={"Visual": dict(kind="model", asset="walls")}),
    ]
    revision = c("scene.patch", base=imported["revision"], ops=ops, requestKey="scene")["revision"]
    state = build(c, stage, revision)
    report = imported["details"]["report"]
    state.update(source=dict(virtualTexture=report.get("virtualTexture"), textureDetail=report.get("textureDetail"),
                             glbBytes=source.stat().st_size, importSeconds=round(seconds, 2)))
    return state


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--prepare", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(dir=root / "target", prefix="virtual-check-"))
    out.mkdir(parents=True, exist_ok=True)
    c = Client(args.engine.resolve(), out / "state")
    state_path = out / "state.json"
    if state_path.exists():
        state = json.loads(state_path.read_text())
        c.session = state["session"]
    else:
        state = author(c, out)
        # The same walls cooked at 512, the conventional path, for comparison.
        state["baseline"] = author(Client(args.engine.resolve(), out / "state-baseline"), out, 512, "baseline")
        state_path.write_text(json.dumps(state, indent=2))
    meta = json.loads((Path(state["app"]) / "scenery.json").read_text())
    layers = [m for m in meta["materials"] if m.get("virtualEdge")]
    print("Prepared", state["build"], "virtual layers", [(m["slot"], m["virtualEdge"]) for m in layers], "at", out, flush=True)
    assert len(layers) == 2 and all(m["virtualEdge"] == EDGE for m in layers), meta["materials"]
    pages = sorted(p.name for p in (Path(state["app"]) / "materials").glob("*-v*-*-*.mat"))
    assert len(pages) == 2 * 84, len(pages)
    if args.prepare:
        return
    subprocess.run(["node", "tests/virtual-texturing.mjs", str(out)], cwd=root, check=True, timeout=900)


if __name__ == "__main__":
    main()
