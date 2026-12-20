"""Write a character GLB that carries what skin and hair need, and import it.

The file is the working example for an exporter: a head with `_THICKNESS`
on a skin material, hair cards with `_FLOW` on a hair material that asks
for strands, and a version 1 `extras.psychoengine` on both materials. The
import report must show every part of it was read.

    python3 -B tests/character_payload.py --engine ./pe [--out target/character-payload] [--keep FILE.glb]
"""
import argparse
import json
import math
import os
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path


class Buffer:
    """A glTF binary buffer and its accessors."""

    def __init__(self):
        self.data = bytearray()
        self.views = []
        self.accessors = []

    def add(self, kind, component, rows, bounds=False):
        code, width = {"f": (5126, 4), "H": (5123, 2), "I": (5125, 4)}[component]
        flat = [x for row in rows for x in (row if isinstance(row, (list, tuple)) else [row])]
        while len(self.data) % 4:
            self.data.append(0)
        start = len(self.data)
        self.data += struct.pack(f"<{len(flat)}{component}", *flat)
        self.views.append(dict(buffer=0, byteOffset=start, byteLength=len(flat) * width))
        accessor = dict(bufferView=len(self.views) - 1, componentType=code, count=len(rows), type=kind)
        if bounds:
            accessor["min"] = [min(r[i] for r in rows) for i in range(3)]
            accessor["max"] = [max(r[i] for r in rows) for i in range(3)]
        self.accessors.append(accessor)
        return len(self.accessors) - 1


def head(buffer, radius=0.09, centre=(0.0, 1.6, 0.0), rings=12, spokes=20):
    """A sphere for the head. One vertex in four states its own depth."""
    positions, normals, uvs, depth, indices = [], [], [], [], []
    for ring in range(rings + 1):
        polar = math.pi * ring / rings
        for spoke in range(spokes + 1):
            turn = 2 * math.pi * spoke / spokes
            n = (math.sin(polar) * math.cos(turn), math.cos(polar), math.sin(polar) * math.sin(turn))
            positions.append([centre[i] + radius * n[i] for i in range(3)])
            normals.append(list(n))
            uvs.append([spoke / spokes, ring / rings])
            # Metres of body under the vertex. Zero leaves it to the importer.
            depth.append(0.004 if (ring + spoke) % 4 == 0 else 0.0)
    for ring in range(rings):
        for spoke in range(spokes):
            a = ring * (spokes + 1) + spoke
            b = a + spokes + 1
            indices += [a, a + 1, b, a + 1, b + 1, b]
    return dict(attributes=dict(POSITION=buffer.add("VEC3", "f", positions, True), NORMAL=buffer.add("VEC3", "f", normals),
                                TEXCOORD_0=buffer.add("VEC2", "f", uvs), _THICKNESS=buffer.add("SCALAR", "f", depth)),
                indices=buffer.add("SCALAR", "H", indices), material=0), sum(d > 0 for d in depth)


def cards(buffer, count=6, length=0.3, width=0.05):
    """Hair cards hanging behind the head. V runs from the root, at 0, to the tip."""
    positions, normals, uvs, flow, indices = [], [], [], [], []
    rows = 6
    for card in range(count):
        x = (card - (count - 1) / 2) * width * 1.1
        for row in range(rows + 1):
            t = row / rows
            for side in (0, 1):
                positions.append([x + side * width, 1.68 - t * length, -0.1 - 0.02 * t])
                normals.append([0.0, 0.0, -1.0])
                uvs.append([(card + side) / count, t])
                # Root to tip in the mesh's own space, with glTF's axes: Y up.
                flow.append([0.0, -1.0, -0.066])
        base = card * (rows + 1) * 2
        for row in range(rows):
            a = base + row * 2
            indices += [a, a + 2, a + 1, a + 1, a + 2, a + 3]
    return dict(attributes=dict(POSITION=buffer.add("VEC3", "f", positions, True), NORMAL=buffer.add("VEC3", "f", normals),
                                TEXCOORD_0=buffer.add("VEC2", "f", uvs), _FLOW=buffer.add("VEC3", "f", flow)),
                indices=buffer.add("SCALAR", "H", indices), material=1), len(positions)


def character():
    buffer = Buffer()
    skin, stated = head(buffer)
    hair, combed = cards(buffer)
    carried = lambda **settings: dict(psychoengine=dict(version=1, **settings))
    document = dict(
        asset=dict(version="2.0", generator="tests/character_payload.py"),
        scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0, name="character")],
        materials=[
            dict(name="Example.skin", pbrMetallicRoughness=dict(baseColorFactor=[0.72, 0.5, 0.4, 1], roughnessFactor=0.55, metallicFactor=0),
                 extras=carried(shading=dict(family="skin", weight=0.63))),
            dict(name="Example.hair", doubleSided=True,
                 pbrMetallicRoughness=dict(baseColorFactor=[0.2, 0.13, 0.08, 1], roughnessFactor=0.5, metallicFactor=0),
                 extras=carried(shading=dict(family="hair", weight=0.66, roughness=0.47), groom=dict(strands=600))),
        ],
        meshes=[dict(primitives=[skin, hair])],
        buffers=[dict(byteLength=len(buffer.data))], bufferViews=buffer.views, accessors=buffer.accessors)
    text = json.dumps(document, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    binary = bytes(buffer.data) + b"\0" * (-len(buffer.data) % 4)
    glb = (b"glTF" + struct.pack("<II", 2, 28 + len(text) + len(binary))
           + struct.pack("<I", len(text)) + b"JSON" + text + struct.pack("<I", len(binary)) + b"BIN\0" + binary)
    return glb, stated, combed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, required=True, help="pe launcher")
    parser.add_argument("--out", type=Path, help="folder for the project. A temporary one by default")
    parser.add_argument("--keep", type=Path, help="also write the GLB here")
    args = parser.parse_args()
    glb, stated, combed = character()
    if args.keep:
        args.keep.write_bytes(glb)
    out = (args.out or Path(tempfile.mkdtemp(prefix="character-payload-"))).resolve()
    marker = out / ".character-payload"
    if out.exists() and any(out.iterdir()):
        if not marker.is_file():
            parser.error(f"{out} is not empty and was not written by this script")
        shutil.rmtree(out)
    out.mkdir(parents=True, exist_ok=True)
    marker.write_text("Written by tests/character_payload.py. The next run replaces this folder.\n")
    binary = args.engine.resolve()
    env = dict(os.environ, ENGINE_STATE=str(out / "state"), HEADLESS="1")
    for key in ("ENGINE_SOCKET", "ENGINE_HOME"):
        env.pop(key, None)
    session = None

    def call(op, fails=False, **params):
        if session:
            params["session"] = session
        proc = subprocess.run([str(binary), op, json.dumps(params)], text=True, env=env, capture_output=True,
                              timeout=600, cwd=str(binary.parent))
        if fails:
            assert proc.returncode, f"{op} should have failed"
            return proc.stdout
        if proc.returncode:
            raise RuntimeError(f"{op}: {proc.stdout[:2000]} {proc.stderr[:600]}")
        return json.loads(proc.stdout)

    project = out / "project"
    revision = call("project.create", path=str(project), template="blank", requestKey="new")["revision"]
    session = call("session.open", project=str(project), requestKey="open")["session"]
    (project / "assets").mkdir(exist_ok=True)
    (project / "assets/example.glb").write_bytes(glb)
    credit = dict(author="tests/character_payload.py", license="Generated for this test.", distribute=True)

    # No material settings: the file carries its own.
    imported = call("asset.import", id="example", path="assets/example.glb", base=revision, requestKey="import",
                    settings=dict(visual=True, pivot="floor"), **credit)
    report = imported["details"]["report"]
    assert report["carried"] == dict(version=1, materials=["Example.hair", "Example.skin"]), report.get("carried")
    pieces = call("models.inspect", id="example", table="pieces", limit=16)["rows"]
    # The head, the cards, and the strands that grew on them.
    kinds = [((row.get("material") or {}).get("shading") or {}).get("family", "standard") for row in pieces]
    assert kinds == ["skin", "hair", "hair"], pieces
    depth = report["skinThickness"]
    assert depth["authored"] == stated and depth["vertices"] > stated, depth
    flow = report["fibreFlow"]
    assert flow["authored"] == combed and flow["fromUv"] == 0, flow
    groom = report["groom"]
    assert groom["strands"] + groom["bare"] == 600 and groom["cards"] == 6 and groom["strands"] > 500, groom
    assert 250 < groom["meanLengthMm"] < 320, groom

    # A setting given at import wins over the one the file carries.
    again = call("asset.import", id="plain", path="assets/example.glb", base=imported["revision"], requestKey="import-plain",
                 settings=dict(visual=True, pivot="floor", materials={"Example.hair": dict(groom=False)}), **credit)
    assert "groom" not in again["details"]["report"], again["details"]["report"].get("groom")

    # A newer payload is refused by name, not read as version 1.
    newer = glb.replace(b'"version":1,"shading":{"family":"skin"', b'"version":9,"shading":{"family":"skin"')
    assert newer != glb and len(newer) == len(glb)
    (project / "assets/newer.glb").write_bytes(newer)
    refusal = call("asset.import", fails=True, id="newer", path="assets/newer.glb", base=again["revision"],
                   requestKey="import-newer", settings=dict(visual=True, pivot="floor"), **credit)
    assert "reads version 1" in refusal, refusal[:400]

    print(json.dumps(dict(carried=report["carried"], skinThickness=depth, fibreFlow=flow, groom=groom), indent=1))
    print("character payload checks passed")
    if not args.out:
        shutil.rmtree(out)


if __name__ == "__main__":
    main()
