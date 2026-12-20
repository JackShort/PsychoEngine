"""Author a triangle-limited scene and build it clustered and conventional.

A dense two-material sheet of about 330,000 triangles stands in a grid of
static, full-size copies: 64 by default, about 21 million source triangles.
--density sets the sheet's columns (rows are four fifths of them) to sweep
model size; --columns and --rows set the grid of copies.
Both builds come from the same revision; only the clustered setting differs:
the import asks for clusters and the rebuild turns them off.
Measure them with tests/e2e/cluster-measure.mjs --shots dense in the browser and
tests/e2e/dense_desktop.py in the desktop player.

  python3 tests/e2e/dense_geometry.py --out target/dense-check [--density 320] [--columns 8 --rows 8]
  node tests/e2e/cluster-measure.mjs target/dense-check --shots dense --repeat 3
"""
import argparse
import json
from math import sin, cos, pi
from pathlib import Path
import struct
import zlib

from clustered_geometry import build
import sys as _sys; from pathlib import Path as _Path; _sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "plugins"))
from visual_diagnostics import Client, root


def dense(path, cols=320, rows=256):
    """Two upright 4 x 4 m panels side by side, rippled in depth, with a
    checker texture and 32-bit indices."""
    data = bytearray()
    views, accessors, panels = [], [], []

    def view(raw):
        data.extend(bytes((-len(data)) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(views)-1

    def attribute(rows_, code, component, kind, bounds=False):
        count = len(rows_[0])
        pack = struct.Struct("<" + str(count) + code).pack
        meta = dict(bufferView=view(b"".join(pack(*row) for row in rows_)), componentType=component,
                    count=len(rows_), type=kind)
        if bounds:
            meta.update(min=list(map(min, zip(*rows_))), max=list(map(max, zip(*rows_))))
        accessors.append(meta)
        return len(accessors)-1

    def chunk(key, raw):
        return struct.pack(">I", len(raw)) + key + raw + struct.pack(">I", zlib.crc32(key+raw))

    head = struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0)
    pixels = b"".join(bytes([0]) + b"".join(bytes([200 + 50*((x//16+y//16)%2)])*3
                        for x in range(64)) for y in range(64))
    image = view(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))
    for side in [0, 1]:
        points, uv, ids = [], [], []
        for j in range(rows+1):
            v = j/rows
            for i in range(cols+1):
                u = i/cols
                ripple = (.3*sin(11*u+4*v)*cos(16*v)+.06*sin(70*u+7*v)*cos(56*v)+.015*sin(240*u)*cos(190*v))
                points.append((4*(side-1+u), 4*v, ripple*sin(pi*u)*sin(pi*v)))
                uv.append((u*4, v*4))
                if j and i:
                    d = j*(cols+1)+i
                    a = d-cols-2
                    ids.extend([(a,), (a+1,), (d,), (d,), (d-1,), (a,)])
        panels.append(dict(material=side, indices=attribute(ids, "I", 5125, "SCALAR"), attributes=dict(
            POSITION=attribute(points, "f", 5126, "VEC3", True), TEXCOORD_0=attribute(uv, "f", 5126, "VEC2"))))
    materials = [dict(name=name, doubleSided=True, pbrMetallicRoughness=dict(
        metallicFactor=.1, roughnessFactor=.5, baseColorFactor=color+[1], baseColorTexture=dict(index=0)))
        for (name, color) in [("clay", [.62,.36,.22]), ("slate", [.2,.3,.36])]]
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=panels)], materials=materials, textures=[dict(source=0)],
                 images=[dict(mimeType="image/png", bufferView=image)], bufferViews=views, accessors=accessors,
                 buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" "*((-len(blob)) % 4)
    data.extend(bytes((-len(data)) % 4))
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28+len(blob)+len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)
    return 2*cols*rows*2


def grid(columns, rows):
    """Copies in rows facing the camera, 9 m apart across and 6 m deep."""
    return [("sheet%d_%d" % (i, j), 9*(i-(columns-1)/2), -6*j) for j in range(rows) for i in range(columns)]


def size(app):
    """Bytes of the files a player downloads, without the page itself."""
    files = [p for p in Path(app).rglob("*") if p.is_file()]
    scenery = sum(p.stat().st_size for p in files if "scenery" in p.parts or p.name.startswith("scenery"))
    return dict(total=sum(p.stat().st_size for p in files), scenery=scenery, files=len(files))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    parser.add_argument("--columns", type=int, default=8)
    parser.add_argument("--rows", type=int, default=8)
    parser.add_argument("--density", type=int, default=320)
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    c = Client(args.engine.resolve(), out/"state")
    stage = out/"project"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    source = stage/"assets/dense.glb"
    source.parent.mkdir(exist_ok=True)
    triangles = dense(source, args.density, args.density*4//5)
    imported = c("asset.import", base=opened["revision"], id="dense", path="assets/dense.glb",
                 author="Engine test", license="Original generated fixture", distribute=True, requestKey="import",
                 settings=dict(visual=True, triangles=500000, clustered=True))
    copies = grid(args.columns, args.rows)
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0,2,8])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0,2,-40], fov=45)),
    ] + [dict(op="create", id=id, at=[x,0,z], components={"Visual":dict(kind="model", asset="dense")})
         for id, x, z in copies]
    revision = c("scene.patch", base=imported["revision"], ops=ops, requestKey="scene")["revision"]
    state = build(c, stage, revision)
    meta = json.loads((Path(state["app"])/"scenery.json").read_text())
    assert meta["visuals"].get("hierarchy") and not meta["visuals"].get("conventional"), meta["visuals"].get("conventional")
    asset = c("asset.inspect", revision=revision, id="dense", verify=True)
    off = c("models.refinement", base=revision, id="dense", digest=asset["asset"]["digest"], mode="off",
            requestKey="conventional")["revision"]
    plain = build(c, stage, off, "build-conventional")
    check = json.loads((Path(plain["app"])/"scenery.json").read_text())
    assert not check["visuals"].get("hierarchy") and check["visuals"]["conventional"], check["visuals"]
    summary = dict(sourceTriangles=triangles, copies=len(copies), sceneTriangles=triangles*len(copies),
                   clustered=size(state["app"]), conventional=size(plain["app"]),
                   groups=len(meta["visuals"]["hierarchy"]), pages=len(meta["pages"]),
                   nodes=sum(len(g["nodes"]) for g in meta["visuals"]["hierarchy"]))
    state["dense"] = summary
    (out/"state.json").write_text(json.dumps(state, indent=2))
    (out/"state-conventional.json").write_text(json.dumps(plain, indent=2))
    print("Prepared", json.dumps(summary), flush=True)


if __name__ == "__main__":
    main()
