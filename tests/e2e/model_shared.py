"""Build, recolour, inspect, merge and export models using project materials.

Pass --reference for the Rust CLI and --metal to check native previews too.
"""
import argparse
from pathlib import Path
import json
import re
import struct

from model_authoring import Client, root, workplace, png


TANK = """pub fn model() needs { Recipe } {
    let hull = shared_material("hull", "painted_steel")
    let brass = material("brass", .Brass)
    part("tank", box(1.0, 1.0, 2.0), material: hull)
    part("cap", cylinder(0.2, 0.1).on(point([0.0, 1.0, 0.0])), material: brass)
    part("foot", box(0.2, 0.2, 0.2).paint(hull, on: "top").on(point([2.0, 0.0, 0.0])), material: brass)
}"""

OLD = """const hull = material("hull", { shared: "painted_steel" })
part("tank", box(1, 1, 2), { material: hull })
part("cap", cylinder(0.2, 0.1).on([0, 1, 0]), { material: material("brass") })
part("foot", box(0.2, 0.2, 0.2).paint(hull, "top").on([2, 0, 0]), { material: "brass", parent: null })
"""


def denied(fn, code):
    try:
        fn()
    except RuntimeError as exc:
        assert code in str(exc), exc
        return str(exc)
    raise AssertionError("accepted invalid input, expected " + code)


def head(c):
    return c("session.attach")["revision"]


def patch(c, key, *ops):
    return c("scene.patch", ops=list(ops), base=head(c), requestKey=key)


def paint(name, color):
    return {"op": "material.set", "id": name, "material": {"color": color, "roughness": .3, "metallic": 0}}


def build(c, name, key, **args):
    args.setdefault("views", [])
    return c("model.build", id=name, base=head(c), quality="draft", requestKey=key, **args)


def look(c, name="tank", **args):
    return c("model.inspect", id=name, **args)


def glb(folder, c, name, expected):
    output = c("model.export", id=name, path="dist/" + name + ".glb", requestKey="export-" + name)
    assert any("plain version" in message for message in output["notices"]), output
    data = (folder / output["path"]).read_bytes()
    size, = struct.unpack_from("<I", data, 12)
    doc = json.loads(data[20:20 + size])
    material = next(m for m in doc["materials"] if m["name"] == "hull")
    properties = material["pbrMetallicRoughness"]
    color = properties["baseColorFactor"]
    assert color[expected] > 2 * color[(expected + 1) % 3], material
    roughness = .9 if name == "rust" else .3
    assert abs(properties["roughnessFactor"] - roughness) < 1e-3, material
    return output


def asset(folder, name="tank"):
    return json.loads((folder / ("assets/" + name + ".asset.json")).read_text())


def bindings(folder, name, expected, count):
    model = asset(folder, name)
    assert model["settings"]["materials"]["hull"]["material"] == expected, model["settings"]
    raw = (folder / model["source"]).read_bytes()
    size, = struct.unpack_from("<I", raw, 4)
    assert raw[:4] == b"VMD1"
    pieces = json.loads(raw[20:20 + size])["pieces"]
    hulls = [p for p in pieces if p.get("material_name") == "hull"]
    assert len(hulls) >= count, pieces
    for p in pieces:
        material = p.get("material", {})
        if p in hulls:
            assert material["materialRef"] == expected and material.get("color", [1] * 4) == [1] * 4, material
        else:
            assert "materialRef" not in material, p
    return model["digest"]


def view(c, style, rev=None):
    args = {} if rev is None else {"revision": rev}
    result = look(c, views=["front"], look=style, **args)
    if style != "quick":
        assert result.get("look") == style and "missing" not in result[style], result
    path = Path(result["previews"][0])
    width, height, channels, rows = png(path)
    # Check actual pixels, including the hue inside the subject's front face.
    return [sum(row[x * channels + k] for row in rows[height // 3:2 * height // 3]
                for x in range(width // 8, 7 * width // 8)) for k in range(3)]


def script(c):
    def program(color, missing=False):
        name = "ghost" if missing else "staged"
        body = {"calls": [
            {"op": "scene.patch", "args": {"ops": [paint("staged", color)]}},
            {"op": "model.build", "args": {"id": "next", "quality": "draft", "views": [],
                                         "source": TANK.replace("painted_steel", name)}},
            {"op": "model.inspect", "args": {"id": "next"}},
        ], "return": ["$calls.1.shared", "$calls.2.shared"]}
        return ('@deterministic\npub fn run(_state: str, _input: str) -> Result<str, str> {\n'
                '    .Ok(r###"' + json.dumps(body, separators=(",", ":")) + '"###)\n}\n')

    original = head(c)
    denied(lambda: c("script.run", source=program("#ef5e51", True), requestKey="failed-script"), "ghost")
    assert head(c) == original
    result = c("script.run", source=program("#ef5e51"), requestKey="script")
    assert result["result"] == [{"hull": "staged"}] * 2, result
    assert look(c, "next")["shared"]["hull"] == "staged"
    print("One user program applied material settings, built the mesh and inspected it. A failed program rolled back.")


def run(engine, out, reference, metal):
    folder = out / "project"
    c = Client(engine, out / "state")
    c("project.create", path=str(folder), id="materials", template="blank", requestKey="create")
    c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]
    source = OLD if reference else TANK
    err = denied(lambda: build(c, "tank", "missing", source=source), "unknown_shared_material")
    assert "code of the scene" in err, err
    patch(c, "paint", paint("painted_steel", "#2c5f8f"))
    first = build(c, "tank", "build", source=source, views=["front"])
    assert first["shared"] == {"hull": "painted_steel"} and "stand-in" in str(first["notices"]), first
    assert look(c)["shared"] == first["shared"]
    original = head(c)
    if not reference:
        digest = bindings(folder, "tank", "painted_steel", 2)
    glb(folder, c, "tank", 2)
    print("Multiple painted slots, shared bindings and plain export verified.", first["triangles"])
    styles = ("quick", "game", "traced") if metal else ("quick",)
    views = {style: view(c, style) for style in styles}
    patch(c, "red", paint("painted_steel", "#8f2c2c"))
    for style, blue in views.items():
        red = view(c, style)
        print(style, blue, red)
        assert red[0] > blue[0] and red[2] < blue[2]
        if style == "quick":
            assert view(c, style, original) == blue
    again = build(c, "tank", "again")
    assert "3 of 3 colliders" in again["ms"]["reused"], again["ms"]
    if not reference:
        assert bindings(folder, "tank", "painted_steel", 2) == digest
    denied(lambda: patch(c, "remove", {"op": "material.remove", "id": "painted_steel"}), "model:tank:hull")
    patch(c, "instance", {"op": "material.instance", "id": "rusty_steel",
                           "instance": {"parent": "painted_steel", "roughness": .9}})
    build(c, "rust", "rust", source=source.replace("painted_steel", "rusty_steel"))
    glb(folder, c, "rust", 0)
    if not reference:
        bindings(folder, "rust", "rusty_steel", 2)
    typo = source.replace("painted_steel", "painted_stel")
    err = denied(lambda: build(c, "other", "typo", source=typo), "unknown_shared_material")
    assert "'known': ['painted_steel', 'rusty_steel']" in err and "painted_steel" in err, err
    guide = c("guide", topic="model materials")["guide"]
    snippets = re.findall(r"```[^\n]*\n([\s\S]+?)```", guide)
    example = next(text for text in snippets if "painted_steel" in text)
    made = build(c, "manual", "manual", source=example)
    assert made["shared"] == {"hull": "painted_steel"} and made["report"]["ok"], made
    print("Recolour, stable asset, inherited fields, typo suggestion and guide program verified.")
    if not reference:
        script(c)

    patch(c, "make-missing", paint("side", "#8f2c2c"))
    c("branch.fork", name="peer", revision=head(c), requestKey="fork")
    peer = Client(engine, out / "other")
    peer.session = peer("session.open", project=str(folder), branch="peer", requestKey="another")["session"]
    build(c, "side", "side", source=source.replace("painted_steel", "side"))
    patch(peer, "gone", {"op": "material.remove", "id": "side"})
    c("branch.merge", base=head(c), requestKey="merge", **{"from": "peer"})
    seen = look(c, "side", views=["front"])
    assert seen["findings"][0]["code"] == "shared_material_missing", seen
    denied(lambda: build(c, "side", "strict", strict=True), "model_has_problems")
    rebuilt = build(c, "side", "rebuild")
    assert not rebuilt["report"]["ok"] and "shared_material_missing" in str(rebuilt["report"])
    exported = c("model.export", id="side", path="dist/gone.glb", requestKey="gone-export")
    assert exported["findings"][0]["code"] == "shared_material_missing", exported
    print("A material removed in a peer branch is reported on inspection, strict check, rebuild and export.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--metal", action="store_true")
    options = parser.parse_args()
    with workplace(options.out, "model-shared-") as directory:
        run(options.engine.resolve(), directory, options.reference, options.metal)
