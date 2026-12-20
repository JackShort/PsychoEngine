"""A dense rippled sheet with an alpha-tested texture full of round holes.

The alpha test keeps about 70% of the texture. Simplifying the sheet must
keep the area its alpha test covers. Written for tests/e2e/clustered_geometry.py.
"""
from math import sin, cos, pi
import json
import struct
import zlib


def lattice(path, width=2.4, height=2.0, cols=96, rows=80):
    data = bytearray()
    views, accessors = [], []

    def view(raw):
        data.extend(bytes((-len(data)) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(views)-1

    def accessor(rows_, code, component, kind, bounds=False):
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

    # 64 x 64 RGBA: a 2 x 2 grid of round holes, radius 10 of 16.
    edge = 64
    head = struct.pack(">IIBBBBB", edge, edge, 8, 6, 0, 0, 0)
    lines = []
    for y in range(edge):
        row = bytearray([0])
        for x in range(edge):
            dx, dy = (x % 32) - 15.5, (y % 32) - 15.5
            clear = dx*dx + dy*dy < 100
            row += bytes([180, 196, 120, 0 if clear else 255])
        lines.append(bytes(row))
    image = view(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(b"".join(lines)))
                 + chunk(b"IEND", b""))
    points, uv, ids = [], [], []
    for j in range(rows+1):
        v = j/rows
        for i in range(cols+1):
            u = i/cols
            ripple = .09*sin(9*u+2*v)*cos(7*v)*sin(pi*u)*sin(pi*v)
            points.append((width*(u-.5), height*v, ripple))
            uv.append((u*6, v*5))
            if j and i:
                d = j*(cols+1)+i
                a = d-cols-2
                ids.extend([(a,), (a+1,), (d,), (d,), (d-1,), (a,)])
    primitive = dict(material=0, indices=accessor(ids, "H", 5123, "SCALAR"), attributes=dict(
        POSITION=accessor(points, "f", 5126, "VEC3", True), TEXCOORD_0=accessor(uv, "f", 5126, "VEC2")))
    materials = [dict(name="lattice", doubleSided=True, alphaMode="MASK", alphaCutoff=.5,
                      pbrMetallicRoughness=dict(metallicFactor=0., roughnessFactor=.6, baseColorTexture=dict(index=0)))]
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=[primitive])], materials=materials, textures=[dict(source=0)],
                 images=[dict(mimeType="image/png", bufferView=image)], bufferViews=views, accessors=accessors,
                 buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" "*((-len(blob)) % 4)
    data.extend(bytes((-len(data)) % 4))
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28+len(blob)+len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)
