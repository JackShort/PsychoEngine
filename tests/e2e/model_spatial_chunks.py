"""Exercise post-weld terrain partitioning, shared vertices and local material addresses."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import statistics
import struct
import zlib

from model_authoring import Client, root, workplace
from surface_views import FORMATS


def terrain(path, nx=64, nz=64, span=120.0):
    """Same 24,576-corner ridge, hard normals and UV seam as the Rust regression."""
    def f32(x):
        return struct.unpack("<f", struct.pack("<f", x))[0]

    positions, normals, uvs = [], [], []
    for z in range(nz):
        for x in range(nx):
            right = x >= nx // 2
            for i in (0, 2, 1, 1, 2, 3):
                ix, iz = x + i % 2, z + i // 2
                a, b = f32(ix / nx), f32(iz / nz)
                y = max(0, ix - nx // 2) * f32(.05)
                positions.append((a * span, y, b * span))
                normals.append((.6, .8, 0) if right else (0, 1, 0))
                uvs.append((a * .5 + (.5 if right else 0), b))
    body, views, accessors = bytearray(), [], []
    for kind, fmt, rows in [
        ("VEC3", "3f", positions), ("VEC3", "3f", normals),
        ("VEC2", "2f", uvs), ("SCALAR", "I", [(i,) for i in range(len(positions))]),
    ]:
        start = len(body)
        pack = struct.Struct("<" + fmt).pack
        for row in rows:
            body.extend(pack(*row))
        accessors.append(dict(bufferView=len(views), type=kind, count=len(rows),
                              componentType=5125 if fmt == "I" else 5126))
        views.append(dict(buffer=0, byteOffset=start, byteLength=len(body) - start))
    accessors[0].update(min=list(map(min, zip(*positions))), max=list(map(max, zip(*positions))))
    material = dict(name="stone", pbrMetallicRoughness=dict(baseColorFactor=[.7, .7, .7, 1.0]))
    primitive = dict(attributes=dict(POSITION=0, NORMAL=1, TEXCOORD_0=2), indices=3, material=0)
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])],
               nodes=[dict(mesh=0, name="ground")], materials=[material],
               meshes=[dict(primitives=[primitive])], buffers=[dict(byteLength=len(body))],
               bufferViews=views, accessors=accessors)
    raw = json.dumps(doc, separators=(",", ":")).encode()
    raw += b" " * (-len(raw) % 4)
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28 + len(raw) + len(body), len(raw), b"JSON")
                     + raw + struct.pack("<I4s", len(body), b"BIN\0") + body)


def render_local(c, revision, pieces, out):
    """Paint the exported pieces, then survey world positions within each tile."""
    names = {"snow": "#ededff", "slate": "#1a2430"}
    slots = {}
    for i, piece in enumerate(pieces):
        x, z = [(piece["min"][a] + piece["max"][a]) * .5 for a in (0, 2)]
        slots[str(i)] = "snow" if (int(x // 30) + int(z // 30)) % 2 == 0 else "slate"
    ops = [dict(op="material.set", id=k, material=dict(color=v, roughness=.9, metallic=0))
           for k, v in names.items()]
    ops.append(dict(op="create", id="land", at=[-60, 0, -60],
                    components=dict(Visual=dict(kind="model", asset="ground", materials=slots))))
    changed = c("scene.patch", base=revision, ops=ops, requestKey="paint-snow")
    view = dict(eye=[0, 141, 4], target=[0, 0, 0], fov=55)
    shot = c("render.capture", revision=changed["revision"], backend="native", tick=0,
             resolution=[192, 192], camera=view, pathTrace=dict(samples=16, clamp=2),
             passes=["albedo", "position", "indirect", "direct", "color"], requestKey="light-snow")
    exported = c("render.export", manifest=shot["manifest"], path="chunk-light",
                 requestKey="export-snow")
    path = Path(exported["path"])
    about = json.loads((path / "frame.json").read_text())["files"]
    rows = {}
    for name in ("position", "albedo", "indirect"):
        meta = about[name]["buffers"]
        data = zlib.decompress((path / meta["file"]).read_bytes())
        rows[name] = list(struct.iter_unpack(FORMATS[meta["metadata"]["pixelFormat"]], data))
    groups = {k: [] for k in range(16)}
    for i, where in enumerate(rows["position"]):
        x, z = where[0] + 60, where[2] + 60
        # Exclude seams, mixed pixels and empty parts of the image.
        if not (0 <= x < 120 and 0 <= z < 120 and 3 < x % 30 < 27 and 3 < z % 30 < 27):
            continue
        group = int(x // 30) * 4 + int(z // 30)
        groups[group].append(i)
    measured = {}
    for i, pixels in groups.items():
        assert len(pixels) > 750, (i, len(pixels))
        row = {k: round(statistics.mean(sum(rows[k][p][:3]) / 3 for p in pixels), 5)
               for k in ("albedo", "indirect")}
        white = slots[str(i)] == "snow"
        assert (row["albedo"] > .5 if white else row["albedo"] < .18), (i, white, row)
        assert (row["indirect"] > .045 if white else 0 < row["indirect"] < .027), (i, white, row)
        measured[i] = row
        print(i, slots[str(i)], len(pixels), row)
    (out / "reflectance.json").write_text(json.dumps(measured, indent=2))


def run(engine, out, metal=False):
    c = Client(engine, out / "state")
    folder = out / "project"
    c("project.create", template="blank", id="chunked", path=str(folder), requestKey="new")
    session = c("session.open", project=str(folder), branch="main", requestKey="open")
    c.session = session["session"]
    revision = session["revision"]
    assets = folder / "assets"
    assets.mkdir(exist_ok=True)
    terrain(assets / "ground.glb")
    terrain(assets / "threshold.glb", 64, 32)
    terrain(assets / "sparse.glb", 63, 32)

    def cook(name, source="ground", coarse=16000, **options):
        nonlocal revision
        settings = dict(visual=True, triangles=16000, coarseTriangles=coarse, **options)
        result = c("asset.import", id=name, path=f"assets/{source}.glb", requestKey="load-" + name,
                   base=revision, author="Engine tests", license="Generated geometry",
                   distribute=False, settings=settings)
        revision = result["revision"]
        report = result["details"]["report"]
        parts = c("models.mesh", id=name, table="pieces")
        data = (folder / ".engine/blobs" / parts["digest"]).read_bytes()
        assert data[:4] == b"VMD1"
        size, _, _, _ = struct.unpack_from("<IIII", data, 4)
        model = json.loads(data[20:20 + size])
        digest = sha256(data).hexdigest()
        (out / f"{name}.bin").write_bytes(data)
        (out / f"{name}.json").write_text(json.dumps(dict(model=model, report=report, mesh=parts), indent=2))
        print(name, report["parts"], report["vertices"], report["coarseTriangles"],
              report.get("spatialChunks"), digest, flush=True)
        return model, report, digest

    model, report, digest = cook("ground")
    # Complete Rust VMD1 reference bytes, including the shared vertex buffer.
    assert digest == "fbfbbfc494ae6ddb0cc95d803c5b51f740ba1a6731c91ce53240606e24a22f2b"
    pieces = model["pieces"]
    assert len(pieces) == 16
    assert report["vertices"] == 4290 and report["weldedVertices"] == 24576 - 4290
    assert report["spatialChunks"] == dict(batches=1, chunks=16, maxSpanMetres=30)
    assert report["triangles"] == report["coarseTriangles"] == 8192 and not model.get("detail")
    assert sum(p["count"] for p in pieces) == 24576
    assert [(p["min"][0], p["min"][2]) for p in pieces] == [
        (x, z) for x in range(0, 120, 30) for z in range(0, 120, 30)
    ]
    assert cook("repeat")[2] == digest
    lod, low, lod_digest = cook("lod", coarse=1200)
    assert lod_digest == "ca0a1b0a8b08e8627289b8c5add7b4e44619c35cc2280cd7cfaa3d7224375cd8"
    assert lod.get("detail") and len(lod["pieces"]) == len(pieces)
    assert low["vertices"] == 4290 and low["coarseTriangles"] == 1194
    assert [p["min"] for p in lod["pieces"]] == [p["min"] for p in pieces]
    assert [p["max"] for p in lod["pieces"]] == [p["max"] for p in pieces]
    for name, opts in [
        ("unmerged", dict(mergeStatic=False)), ("cluster", dict(clustered=True)),
        ("clusteredobj", dict(clustered={})), ("small", dict(fitWidth=32)),
        ("sparse", dict(source="sparse")), ("units", dict(metresPerUnit=.1)),
    ]:
        _, stats, _ = cook(name, **opts)
        assert stats["parts"] == 1 and "spatialChunks" not in stats
    assert cook("threshold", "threshold")[1]["parts"] > 1
    assert cook("enough", fitWidth=32.01)[1]["parts"] > 1
    assert cook("capped", coarse=3)[1]["parts"] <= 3
    assert cook("single", coarse=1)[1]["parts"] == 1
    assert cook("locked", coarse=500, lockBorders=True, maxCoarseError=.00001)[2] == digest
    args = dict(coarse=1200)
    for key, value in [("disabled", False), ("unset", None)]:
        _, defaults, encoded = cook(key, preserveShells=value, **args)
        assert encoded == lod_digest
        assert "coarsePolicy" not in defaults
    _, policy, _ = cook("preserve", preserveShells=True, **args)
    assert policy["coarsePolicy"]["preserveShells"] is True
    old = revision
    try:
        cook("invalid", preserveShells="yes")
    except RuntimeError as exc:
        assert "preserveShells" in str(exc)
    else:
        raise AssertionError("accepted a non-boolean shell setting")
    assert revision == old
    if metal:
        render_local(c, revision, pieces, out)
    print("Spatial order, shared seam vertices, budget caps and exclusion boundaries verified.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--metal", action="store_true")
    args = parser.parse_args()
    with workplace(args.out, "spatial-chunks-") as path:
        run(args.engine.resolve(), path, args.metal)
