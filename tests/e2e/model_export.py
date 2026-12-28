"""Exercise model.export through the production CLI and an independent GLB reader.

The reader uses Python's standard library only. It decodes EXT_meshopt_compression
to compare the fitted geometry, normals, UVs, skinning and clips before and after
packing. Run with scripts/with-env python3 tests/e2e/model_export.py.
"""
import argparse
import json
import math
from pathlib import Path
import shutil
import struct

from model_authoring import Client, LOCKER, refused, root, workplace

PANEL = LOCKER.replace(
    'part("box", body.paint(oak))',
    'part("box", body.paint(oak), sockets: [socket("holder", point([0.0, 1.0, 0.0]), accepts: ["post"])])',
).replace(
    'finish(FinishMore { atlas: 256u32 })',
    '''clip("open", [track("door", [key(0.0, 0.0), key(1.0, 95.0)])], seconds: 1.2)
    finish(FinishMore { atlas: 256u32, levels: [far(280u32), far(180u32)] })''',
)
HOP = """pub fn model() needs { Recipe } {
    part("body", cylinder(0.1, 1.0).shift([0.0, 0.5, 0.0]))
    rig([bone("low", [0.0, 0.5, 0.0], head: [0.0, 0.0, 0.0]),
         bone("high", [0.0, 1.0, 0.0], parent: "low")])
    clip("only", [track("body", [pose(0.0, shift: [0.0, 0.0, 0.0]), pose(1.0, shift: [0.0, 0.4, 0.0])])])
    clip("nod", [track("high", [pose(0.0, rotate: [0.0, 0.0, 0.0]), pose(1.0, rotate: [0.0, 0.0, 40.0])])])
    clip("grow", [track("high", [pose(0.0, scale: [1.0, 1.0, 1.0]), pose(1.0, scale: [1.0, 1.4, 1.0])])])
}"""


def unzigzag(value):
    return (value >> 1) ^ -(value & 1)


def indices(data, count, stride):
    assert data[0] == 0xD0
    offset, last = 1, [0, 0]
    result = bytearray()
    for _ in range(count):
        delta = shift = 0
        while True:
            byte = data[offset]
            offset += 1
            delta |= (byte & 127) << shift
            if byte < 128:
                break
            shift += 7
            assert shift < 35
        side = delta & 1
        last[side] += unzigzag(delta >> 1)
        result.extend(last[side].to_bytes(stride, "little"))
    assert offset + 4 == len(data)
    return result


def vertices(data, count, stride, transform):
    assert data[0] == 0xA0
    block = min(256, (8192 // stride) & ~15)
    result = bytearray(count * stride)
    offset = 1
    prev = list(data[-stride:])
    for first in range(0, count, block):
        n = min(block, count - first)
        groups = (n + 15) // 16
        for column in range(stride):
            header = offset
            offset += (groups + 3) // 4
            for g in range(groups):
                bits = (0, 2, 4, 8)[(data[header + g // 4] >> (2 * (g % 4))) & 3]
                if bits == 0:
                    codes = [0] * 16
                elif bits == 8:
                    codes = data[offset:offset + 16]
                    offset += 16
                else:
                    mask = (1 << bits) - 1
                    codes = [(b >> shift) & mask for b in data[offset:offset + bits * 2]
                             for shift in range(8 - bits, -1, -bits)]
                    offset += bits * 2
                    for i, code in enumerate(codes):
                        if code == mask:
                            codes[i] = data[offset]
                            offset += 1
                for i in range(min(n - g * 16, 16)):
                    prev[column] = (prev[column] + unzigzag(codes[i])) & 255
                    result[(first + g * 16 + i) * stride + column] = prev[column]
    assert offset + max(stride, 32) == len(data)
    if transform == "EXPONENTIAL":
        for i in range(0, len(result), 4):
            value = int.from_bytes(result[i:i + 3], "little", signed=True)
            exp = struct.unpack_from("b", result, i + 3)[0]
            struct.pack_into("<f", result, i, math.ldexp(value, exp))
    elif transform == "OCTAHEDRAL":
        for i in range(0, len(result), 8):
            x, y, scale = struct.unpack_from("<hhh", result, i)
            z = scale - abs(x) - abs(y)
            if z < 0:
                x -= math.copysign(-z, x)
                y -= math.copysign(-z, y)
            norm = 32767 / math.sqrt(x*x + y*y + z*z)
            struct.pack_into("<hhh", result, i, *(round(q * norm) for q in (x, y, z)))
    else:
        assert transform == "NONE"
    return result


class Glb:
    def __init__(self, path):
        data = path.read_bytes()
        magic, version, length, json_len, kind = struct.unpack_from("<4sIII4s", data)
        assert (magic, version, length, kind) == (b"glTF", 2, len(data), b"JSON")
        binary_len, kind = struct.unpack_from("<I4s", data, 20 + json_len)
        self.doc = json.loads(data[20:20 + json_len])
        self.nodes = {node["name"]: node for node in self.doc["nodes"]}
        self.bin = data[28 + json_len:]
        assert kind == b"BIN\x00" and binary_len == len(self.bin)
        assert binary_len % 4 == json_len % 4 == 0
        self.views = []
        for row in self.doc["bufferViews"]:
            packed = row.get("extensions", {}).get("EXT_meshopt_compression")
            location = packed or row
            assert location["buffer"] == 0
            offset = location.get("byteOffset", 0)
            size = location["byteLength"]
            assert offset % 4 == 0 and 0 < offset + size <= binary_len
            buf = self.bin[offset:offset + size]
            if packed:
                stride, count = packed["byteStride"], packed["count"]
                if packed["mode"] == "INDICES":
                    buf = indices(buf, count, stride)
                else:
                    assert packed["mode"] == "ATTRIBUTES"
                    buf = vertices(buf, count, stride, packed.get("filter", "NONE"))
            assert len(buf) == row["byteLength"]
            self.views.append((buf, row.get("byteStride")))

    def values(self, index):
        row = self.doc["accessors"][index]
        fmt = {5121: "B", 5122: "h", 5123: "H", 5125: "I", 5126: "f"}[row["componentType"]]
        width = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}[row["type"]]
        spec = "<" + fmt * width
        data, stride = self.views[row["bufferView"]]
        step = stride or struct.calcsize(spec)
        scale = {"h": 32767, "B": 255, "H": 65535}[fmt] if row.get("normalized") else 1
        values = [[x / scale for x in struct.unpack_from(spec, data, i * step + row.get("byteOffset", 0))]
                  for i in range(row["count"])]
        assert all(math.isfinite(x) for v in values for x in v)
        return values


def compare(a, b, moved):
    assert a.doc["nodes"] == b.doc["nodes"]
    assert a.doc["meshes"] == b.doc["meshes"]
    assert a.doc.get("animations") == b.doc.get("animations")
    tolerances = {}
    for mesh in a.doc["meshes"]:
        for prim in mesh["primitives"]:
            for key, index in prim["attributes"].items():
                tolerances[index] = {"POSITION": moved + 1e-7, "NORMAL": 0.005, "TANGENT": 0.005,
                                     "TEXCOORD_0": 1 / 65536 + 1e-7}.get(key, 0)
    for i in range(len(a.doc["accessors"])):
        av, bv = a.values(i), b.values(i)
        assert len(av) == len(bv)
        error = max(abs(x - y) for left, right in zip(av, bv) for x, y in zip(left, right))
        assert error <= tolerances.get(i, 0.000011), (i, error, tolerances.get(i))


def check_imported(client, folder, out, export):
    for name, source, triangles, clips, joints in (
        ("panels", "packed", 400, ["open"], 0),
        ("bound", "hop-packed", 124, ["only", "nod", "grow"], 2),
    ):
        target = f"assets/{name}.glb"
        shutil.copyfile(folder / "dist" / f"{source}.glb", folder / target)
        made = client("asset.import", id=name, path=target, base=client("session.attach")["revision"],
                      requestKey="load-" + name, author="Model export test", license="Test only", distribute=False)
        (out / f"{name}-import.json").write_text(json.dumps(made, indent=2))
        report = made["details"]["report"]
        assert report["inputTriangles"] == triangles == report["triangles"]
        assert [clip["name"] for clip in report["clips"]] == clips
        assert report["joints"] == joints
        rebuilt, glb = export("again-" + name, name)
        assert rebuilt["triangles"] == triangles and rebuilt["nodes"]["clips"] == clips
        assert rebuilt["rights"] == dict(author="Model export test", license="Test only", distribute=False)
        assert any("distribute" in msg for msg in rebuilt["notices"])
        if joints:
            assert len(glb.doc["skins"][0]["joints"]) == joints
        else:
            assert report["textureLayers"] == 2 and len(glb.doc["images"]) >= 3
    print("import, re-export, skin, animation, materials and rights passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "model-export-") as out:
        folder = out / "project"
        client = Client(args.engine.resolve(), out / "state")
        client("project.create", template="blank", id="exporter", path=str(folder), requestKey="create")
        client.session = client("session.open", project=str(folder), branch="main", requestKey="open")["session"]

        def build(name, source):
            head = client("session.attach")["revision"]
            return client("model.build", id=name, source=source, base=head, quality="draft",
                          requestKey=f"build-{name}", views=[])

        def export(key, name="locker", target=None, **more):
            path = target if target is not None else f"dist/{key}.glb"
            reply = client("model.export", id=name, path=path, requestKey=key, **more)
            (out / f"{key}.json").write_text(json.dumps(reply, indent=2))
            assert reply["bytes"] == (folder / path).stat().st_size and not reply["issues"]
            return reply, Glb(folder / path)

        built = build("locker", PANEL)
        rows = built["levels"]
        assert [(row["level"], row["triangles"], row["vertices"], row["bytes"]) for row in rows] == [
            (1, 280, 222, 13128), (2, 180, 170, 9640)
        ]
        assert all(row["way"] == "reduced" and row["verdict"] for row in rows)
        assert rows[0]["goodTo"] > rows[1]["goodTo"] > 0
        assert rows[1]["error"] > rows[0]["error"] > 0
        asset = json.loads((folder / "assets/locker.asset.json").read_text())
        assert asset["settings"]["levels"]["rows"] == rows
        print("native progressive levels match the Rust model counts and byte sizes", flush=True)
        plain, a = export("plain", levels=False)
        assert plain["nodes"] == dict(parts=3, sockets=1, joints=1, bones=0, clips=["open"]), plain
        assert 0 < plain["contents"]["vertices"] < plain["triangles"] * 2
        assert a.nodes["door"]["translation"] == [-0.4, 0.5, -0.202] or all(
            abs(x - y) < 1e-6 for x, y in zip(a.nodes["door"]["translation"], [-0.4, 0.5, -0.202]))
        assert 1 in a.nodes["box"]["children"] and a.nodes["door"]["children"] == [2]
        assert a.nodes["holder"]["extras"]["socket"]["accepts"] == ["post"]
        assert len(a.doc["images"]) == 3 and len(a.doc["materials"]) == 2
        for material in a.doc["materials"]:
            assert material["normalTexture"]["index"] == 1
            assert material["occlusionTexture"]["index"] == 2
        assert a.doc["animations"][0]["channels"][0]["target"]["path"] == "rotation"
        print("portable hierarchy, joint, socket, animation and PBR maps passed", flush=True)

        packed, b = export("packed", levels=False, compress=True)
        info = packed["compressed"]
        assert info["from"] == plain["bytes"] and info["to"] == packed["bytes"]
        assert info["needs"] == ["EXT_meshopt_compression", "KHR_mesh_quantization"]
        assert 0 < info["moved"] <= 5e-5
        assert packed["contents"]["bytes"]["geometry"] * 2 < plain["contents"]["bytes"]["geometry"]
        compare(a, b, info["moved"])
        print("independently decoded compressed geometry and animation", info, flush=True)

        small, reduced = export("small", levels=False, budget=dict(maxTexture=128), tangents=False)
        assert small["bytes"] < plain["bytes"] and small["smaller"][0]["to"] == [128, 128]
        assert all(max(image["size"]) <= 128 for image in small["contents"]["bytes"]["images"])
        assert all("TANGENT" not in p["attributes"] for m in reduced.doc["meshes"] for p in m["primitives"])
        refused(lambda: export("bad-budget", budget=dict(maxTexture=0)), "bad_budget")
        refused(lambda: export("unknown-budget", budget=dict(points=18)), "bad_budget")
        refused(lambda: export("over", levels=False, budget=dict(triangles=2)), "over_budget")
        refused(lambda: export("missing-level", level=8), "no_such_level")
        refused(lambda: export("path", target="assets/locker.glb"), "bad_export_path")
        assert not (folder / "dist/over.glb").exists()
        marker = b"old file, must survive a refused export"
        protected = folder / "dist/protected.glb"
        protected.write_bytes(marker)
        refused(lambda: export("collision", target="dist/protected.glb", levels=False), "export_exists")
        assert protected.read_bytes() == marker
        new, _ = export("replace", target="dist/protected.glb", levels=False, replace=True)
        assert new["digest"] == plain["digest"]
        repeated, _ = export("identical", target="dist/protected.glb", levels=False)
        assert new["digest"] == repeated["digest"]
        print("texture limits, no-write budgets, overwrite protection and identical re-export passed", flush=True)

        lod, low = export("lod")
        assert lod["triangles"] == 400 and lod["levels"] == [280, 180]
        assert "MSFT_lod" in low.doc["extensionsUsed"]
        # Parents with dependents keep their transforms. A leaf owns its LODs.
        assert "button.mesh" not in low.nodes and "mesh" in low.nodes["button"]
        for part in ("box.mesh", "door.mesh", "button"):
            entry = low.nodes[part]
            assert len(entry["extensions"]["MSFT_lod"]["ids"]) == 2
            assert len(entry["extras"]["MSFT_screencoverage"]) == 3
        coarse, single = export("coarse", level=2)
        assert coarse["triangles"] == lod["levels"][1] and "MSFT_lod" not in single.doc.get("extensionsUsed", [])
        print("two actual LOD meshes and single-level export", lod["levels"], flush=True)

        build("hop", HOP)
        rigged, rig = export("hop", "hop")
        assert rigged["nodes"]["bones"] == 2 and rigged["nodes"]["clips"] == ["only", "nod", "grow"]
        assert len(rig.doc["skins"]) == 1 and len(rig.doc["skins"][0]["joints"]) == 2
        assert rig.nodes["body.skin"]["skin"] == 0
        assert sorted(c["channels"][0]["target"]["path"] for c in rig.doc["animations"]) == ["rotation", "scale", "translation"]
        prim = rig.doc["meshes"][0]["primitives"][0]
        for weights in rig.values(prim["attributes"]["WEIGHTS_0"]):
            assert abs(sum(weights) - 1) < 1e-6
        compact, other = export("hop-packed", "hop", compress=True)
        compare(rig, other, compact["compressed"]["moved"])
        print("animated skin, moving bone carrier, inverse binds and normalized weights passed", flush=True)
        check_imported(client, folder, out, export)


if __name__ == "__main__":
    main()
