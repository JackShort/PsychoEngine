"""ER-191. Cook rubble and all projected levels from freshly imported closed GLBs."""
import hashlib
import json
import struct

from engine_fixture import fixture


def building(path, span):
    """Six outward faces with split normals and a UV seam per face."""
    corners = [tuple(span[a] if i & (1 << a) else 0 for a in range(3)) for i in range(8)]
    faces = [(0, 4, 6, 2), (1, 3, 7, 5), (0, 1, 5, 4), (2, 6, 7, 3), (0, 2, 3, 1), (4, 5, 7, 6)]
    positions, normals, uvs = [], [], []
    for side, rim in enumerate(faces):
        for i in (0, 1, 2, 0, 2, 3):
            positions.append(corners[rim[i]])
            normals.append(tuple((side % 2 * 2 - 1) if j == side // 2 else 0 for j in range(3)))
            uvs.append(((0, 1, 1, 0)[i], (0, 0, 1, 1)[i]))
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
               nodes=[dict(mesh=0, name="annex")], materials=[material],
               meshes=[dict(primitives=[primitive])], buffers=[dict(byteLength=len(body))],
               bufferViews=views, accessors=accessors)
    raw = json.dumps(doc, separators=(",", ":")).encode()
    raw += b" " * (-len(raw) % 4)
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28 + len(raw) + len(body), len(raw), b"JSON")
                     + raw + struct.pack("<I4s", len(body), b"BIN\0") + body)


def cooked(project, name, expected):
    asset = project.call("asset.inspect", id=name)["asset"]
    blob = (project.root / ".engine/blobs" / asset["digest"]).read_bytes()
    assert blob[:4] == b"VMD1"
    got = hashlib.sha256(blob).hexdigest()
    assert got == expected, (name, got, expected)
    size, mesh, detail, maps = struct.unpack_from("<4I", blob, 4)
    assert len(blob) == 20 + size + mesh + detail + maps
    return json.loads(blob[20:20 + size]), asset["settings"]


def verify(p, name, span, pitch, style, seed, heaps, expected, cut_digest, lod_digest):
    path = p.root / "assets/in" / f"{name}.glb"
    path.parent.mkdir(exist_ok=True, parents=True)
    building(path, span)
    original = p.call("asset.import", base=p.call("session.attach")["revision"], id=name,
                      path=f"assets/in/{name}.glb", settings=dict(visual=True), license="CC0-1.0",
                      author="Generated", distribute=True, requestKey="import" + name)
    cut = name + "-cut"
    broken = p.call("destruction.breakable", base=original["revision"], asset=name, into=cut,
                    recipe=dict(size=pitch, rubble=.5, seed=seed, pattern=dict(type=style)),
                    health=500, requestKey="break" + name)
    full, fracture = cooked(p, cut, cut_digest)
    assert len(fracture["breakable"]["mounds"]) == heaps
    assert full["pieces"][0]["count"] == 3 * expected[0]
    # A one-bit position difference can affect the next collapse and every coarser level.
    thresholds = [900, 480, 210]
    levels = [dict(triangles=count, below=px) for count, px in zip([11500, 4400, 1950], thresholds)]
    settings = dict(triangles=80000, coarseTriangles=750, threshold=97, levels=levels)
    prepared = p.call("models.prepare", base=broken["revision"], id=name + "-lod", source=cut,
                      settings=settings, requestKey="derive" + name)
    lod, _ = cooked(p, name + "-lod", lod_digest)
    report = prepared["details"]["report"]
    assert report["materials"] == fracture["report"]["materials"] == ["concrete", "stone"]
    assert lod["detail"]["threshold"] == 97 and [step["below"] for step in lod["steps"]] == thresholds
    counts = [report["triangles"]] + [s["triangles"] for s in report["levels"]] + [report["coarseTriangles"]]
    assert counts == expected, (name, counts, expected)
    start = 0
    for band, triangles in zip([lod["detail"]] + lod["steps"], expected[:-1]):
        assert band["ranges"] == [[start, triangles * 3]], (name, band)
        start += triangles * 3
    assert lod["pieces"][0]["count"] == expected[-1] * 3
    print(name, heaps, "heaps, projected triangle counts", counts, flush=True)


# Full model digests and level counts from the Rust reference. Seeds exercise
# rounding near a tie in the profile, the slab spin and the slab orientation.
CASES = [
    ("annex", [10, 6, 8], [2.5, 2.5, 2.5], "voronoi", 1, 9,
     [23410, 10709, 4266, 1768, 692],
     "ffe2316bcfa2ff26f867832dc3f17971d899252c0415b35f480d9eb080d1cd09",
     "2c76ef56451bba4dbbf190742fba3f61d18c51b4790dfbf8fd52e63d14a18fc8"),
    ("warehouse", [14.25, 5.5, 8], [2.73, 2.22, 2.15], "masonry", 619, 15,
     [28104, 11421, 4248, 1823, 746],
     "6ff031e05d4926bf40cc698b571696147400a4e9462526b182f2b497258e2cf3",
     "3a564fe3e6d2373ce5f7be325c6a10ae9f1a01e57b7dd8e64a5e3ee3d3372891"),
    ("shed", [12.1, 7.5, 10.25], [3, 2, 2.1], "directional", 7703, 12,
     [39500, 11405, 4290, 1860, 747],
     "4b9a4a6b35824511e4bcc75b0701905ead42f30feeb1a0db894bd9acfbaabe16",
     "58fd01f49f1e0cf6f77b38a1d5094eab009f226fc5d80ba28cea5f360e5c2b5a"),
    ("tower", [8.25, 12.25, 7.5], [2.75, 3.2, 1.75], "voronoi", 23, 6,
     [36420, 11465, 3991, 3497, 733],
     "a0e708921b8277b6902ccd85b21dc972801473cfb3ddaa477020a98267aecffc",
     "d44ab62bafbfe93e6cb588f72dfb102631d9ca511d4a1862f6d47bbb8d4fb213"),
]

if __name__ == "__main__":
    with fixture("fracture-rubble") as (project, _):
        for case in CASES:
            verify(project, *case)
