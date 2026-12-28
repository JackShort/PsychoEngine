"""Check coat geometry, material extensions and their lower resolution meshes.

The counts come from matching origin/main recipes with the same size, seed and
card budget. The checks read the GLB directly from disk and reopen native levels
through the engine.
"""
import argparse
import json
import math
from pathlib import Path
import struct

from model_authoring import Client, root, workplace
from model_export import Glb

BRUSH = """pub fn model() needs { Recipe } {
    let tufts = coat(.Fur, length: 0.06, width: 0.04, cover: 1.5, triangles: 1500, seed: 9, tip: "#965332")
    let wood = material("oak", .Oak)
    part("brush", box(0.4, 0.3, 0.25).paint(wood), coats: [tufts])
    finish(FinishMore { atlas: 256u32, levels: [far(640u32), far(96u32)] })
}"""

SHADERS = """pub fn model() needs { Recipe } {
    let pane = material("pane", .Glass, surface: surface(.Glass, weight: 0.75, ior: 1.42), shadow: false)
    let enamel = material("coat", .Paint, surface: surface(.Clearcoat, weight: 0.6, roughness: 0.12, ior: 1.55),
                          brushed: 0.4, brushed_turn: 0.8)
    let steel = material("solid", .Steel)
    part("glass", box(0.2, 0.2, 0.1).paint(pane))
    part("paint", box(0.2, 0.2, 0.1).shift([0.25, 0.0, 0.0]).paint(enamel))
    part("bare", box(0.2, 0.2, 0.1).shift([0.5, 0.0, 0.0]).paint(steel))
    finish(FinishMore { bake: false })
}"""


def check_coat(glb):
    doc = glb.doc
    mesh, middle, last = doc["meshes"]
    names = [row["name"] for row in doc["materials"]]
    assert "fur.coat" in names
    fur = names.index("fur.coat")
    mat = doc["materials"][fur]
    assert mat["alphaMode"] == "MASK" and mat["alphaCutoff"] == .5 and mat["doubleSided"]
    pbr = mat["pbrMetallicRoughness"]
    assert abs(pbr["roughnessFactor"] - .82) < 1e-6 and pbr["metallicFactor"] == 0
    texture = doc["textures"][pbr["baseColorTexture"]["index"]]
    png, _ = glb.views[doc["images"][texture["source"]]["bufferView"]]
    assert png.startswith(b"\x89PNG\r\n\x1a\n")
    assert struct.unpack_from(">IIBB", png, 16) == (512, 512, 8, 6)
    assert len(mesh["primitives"]) == len(middle["primitives"]) == 2
    assert len(last["primitives"]) == 1 and last["primitives"][0]["material"] != fur
    for level, triangles, vertices in [(mesh, 1500, 2250), (middle, 632, 948)]:
        card = next(p for p in level["primitives"] if p["material"] == fur)
        assert len(glb.values(card["indices"])) == 3 * triangles
        attr = card["attributes"]
        for name in ("POSITION", "NORMAL", "TEXCOORD_0", "COLOR_0"):
            assert len(glb.values(attr[name])) == vertices
        assert doc["accessors"][attr["COLOR_0"]]["componentType"] == 5123
        assert len({tuple(c) for c in glb.values(attr["COLOR_0"])}) > 10
    coverage = glb.nodes["brush"]["extras"]["MSFT_screencoverage"]
    assert len(coverage) == 3 and coverage[0] >= coverage[1] > coverage[2] == 0


def check_layers(glb):
    materials = {m["name"]: m for m in glb.doc["materials"]}
    glass, coat, solid = [materials[key] for key in ("pane", "coat", "solid")]
    assert glass.get("alphaMode", "OPAQUE") == "OPAQUE"
    pane = glass["extensions"]
    assert pane["KHR_materials_transmission"]["transmissionFactor"] == .75
    close = lambda a, b: math.isclose(a, b, abs_tol=1e-6)
    assert close(pane["KHR_materials_ior"]["ior"], 1.42)
    assert not glass["extras"]["psychoengine"]["shading"]["castsShadow"]
    lacquer = coat["extensions"]["KHR_materials_clearcoat"]
    assert close(lacquer["clearcoatFactor"], .6) and close(lacquer["clearcoatRoughnessFactor"], .12)
    brush = coat["extensions"]["KHR_materials_anisotropy"]
    assert close(brush["anisotropyStrength"], .4) and close(brush["anisotropyRotation"], .8)
    assert solid["extras"]["psychoengine"]["shading"]["conductor"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "model-materials-") as out:
        folder = out / "project"
        client = Client(args.engine.resolve(), out / "state")
        client("project.create", id="materials", template="blank", path=str(folder), requestKey="create")
        client.session = client("session.open", project=str(folder), branch="main", requestKey="open")["session"]
        for name, source in (("brush", BRUSH), ("shaders", SHADERS)):
            head = client("session.attach")["revision"]
            built = client("model.build", id=name, source=source, base=head, views=[], requestKey=f"build-{name}")
            (out / f"{name}.json").write_text(json.dumps(built, indent=2))
            path = f"dist/{name}.glb"
            saved = client("model.export", id=name, path=path, requestKey=f"export-{name}")
            (out / f"{name}-export.json").write_text(json.dumps(saved, indent=2))
            glb = Glb(folder / path)
            if name == "brush":
                assert built["triangles"] == 1512
                rows = built["levels"]
                assert [(r["triangles"], r["vertices"], r["bytes"]) for r in rows] == [
                    (640, 968, 50272), (8, 20, 976)]
                assert saved["levels"] == [640, 8]
                check_coat(glb)
                # VMD1 requires a nonempty range on the invisible piece. The
                # final native level omits the coat with a zero-area triangle.
                for level, count in ((1, 640), (2, 9)):
                    result = client("model.compare", high=name, low={"level": level}, views=[], samples=1000)
                    assert result["low"]["triangles"] == count
                print("coat geometry, private colours and progressive card thinning passed", flush=True)
            else:
                check_layers(glb)
                print("glass, clearcoat, anisotropy and conductor flags passed", flush=True)


if __name__ == "__main__":
    main()
