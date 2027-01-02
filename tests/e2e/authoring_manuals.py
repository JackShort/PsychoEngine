"""Run the examples in the model, smoke and reusable kit manuals."""
import argparse
import json
from pathlib import Path
import re

from model_authoring import Client, root, workplace


def blocks(name):
    file = root / "docs" / (name + ".md")
    return re.findall(r"```venom\n([\s\S]+?)```", file.read_text())


def run(engine, out):
    folder = out / "project"
    c = Client(engine, out / "state")
    c("project.create", path=str(folder), template="blank", id="manuals", requestKey="create")
    c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]

    def head():
        return c("session.attach")["revision"]

    for name in ("rhythm", "1.0.0"):
        manifest = json.loads((root / f"kits/cadence/{name}.json").read_text())
        c("kit.apply", base=head(), manifest=manifest, requestKey="install-" + name)
    before = head()
    proposed = c("kit.generate", id="cadence", generator="line", params={"count": 3, "space": 1.5})
    assert head() == before and len(proposed["code"]) == 3, proposed
    scene = "pub fn scene() needs { Scene } {\n    camera([0.0, 2.0, 8.0], [0.0, 1.0, 0.0])\n" + "\n".join(proposed["code"]) + "\n}\n"
    c("scene.build", base=before, source=scene, requestKey="apply-line")
    rows = c("scene.query", component="Driver")["rows"]
    assert len(rows) == 3 and all("cadence.Clock" in row["components"]["Driver"]["components"] for row in rows), rows
    print("Cadence placed three clocks.")
    fire, = blocks("fluid-studio")
    recipe = c("fluid.build", source=fire, id="campfire", base=head(), dryRun=True)
    assert recipe["params"] == {"size": .2}, recipe
    print("Campfire defaults verified.")
    examples = blocks("modeler")
    stand_there(c, head, examples)
    for tag, body, parts in recipes([text for text in examples if not text.startswith("place(")]):
        result = c("model.build", base=head(), id=tag, dryRun=True, views=[], source=body, quality="draft")
        assert result["partCount"] == parts and result["triangles"] > 0, result
        print(tag, result["triangles"], result["size"])


RANGER = """pub fn model() needs { Recipe } {
    part("body", box(0.4, 1.6, 0.3).on(ground()))
    part("arm", box(0.1, 0.1, 0.6).center_at([0.25, 1.3, -0.3]), parent: "body")
    clip("wave", [track("arm", [pose(0.0, rotate: [0.0, 0.0, 0.0]), pose(1.0, rotate: [0.0, 0.0, 40.0])])])
}
"""


def stand_there(c, head, examples):
    """The lines that put a built model in the scene, with a model for each."""
    lines = [text for text in examples if text.startswith("place(")]
    cupboard, = [text for text in examples if "pub fn model()" in text]
    for id, source in (("cupboard", cupboard), ("ranger", RANGER)):
        c("model.build", base=head(), id=id, views=[], source=source, quality="draft", requestKey="model-" + id)
    scene = "pub fn scene() needs { Scene } {\n    camera([0.0, 2.0, 8.0], [0.0, 1.0, 0.0])\n" + "".join(lines) + "}\n"
    built = c("scene.build", base=head(), source=scene, requestKey="stand")
    built = built.get("models") or built["details"]["models"]
    assert set(built) == {"cupboard_1", "ranger_1"}, built
    rows = {row["id"]: row for row in c("scene.query", component="Visual")["rows"]}
    assert rows["ranger_1"]["components"]["Visual"]["clip"] == "wave", rows["ranger_1"]
    print("The built models stand in the scene with", sum(len(one["bodies"]) for one in built.values()), "bodies.")


def recipes(examples):
    """Every example of the modeler's guide in a whole recipe, with the number of its parts.

    A guide shows only the lines that matter, so most of them need shapes to work on."""
    left = list(examples)

    def take(mark):
        found = [text for text in left if mark in text]
        assert len(found) == 1, (mark, len(found))
        left.remove(found[0])
        return found[0]

    def model(lines):
        return "pub fn model() needs { Recipe } {\n" + lines + "\n}\n"

    plain = take("pub fn model()")
    inside = plain.rstrip()[:-1]
    out = [
        ("cupboard", plain, 3),
        ("handle", plain[:plain.index("    let knob")] + take("stock.handle(") + "\n}\n", 3),
        ("coat", model("""    let skin = sphere(0.04)
    let eyes = box(0.05, 0.01, 0.05).shift([0.0, 0.0, -0.03])
""" + take("coat(.Fur")), 1),
        ("scattered", model("""    let boulder = sphere(0.5)
    let tuft = sphere(0.01)
    let plate = box(0.4, 0.02, 0.3).center_at([1.0, 0.0, 0.0])
    let rivet = sphere(0.004)
""" + take("scatter_on(") + """    part("boulder", boulder)
    part("moss", moss, touches: ["boulder"])
    part("plate", plate)
    part("rivets", rivets, touches: ["plate"])
"""), 4),
        ("vine", model("""    let wall = box(1.0, 1.2, 0.3).on(ground())
    let age = param("age", 0.9, min: 0.3, max: 1.5)
    let leaf = box(0.03, 0.002, 0.03)
    let bark = material("bark", .Wood)
    part("wall", wall)
""" + take("vine(")), 2),
        ("forms", model("""    let skull = sphere(0.1)
    let nose = sphere(0.02).center_at([0.0, 0.0, -0.1])
    let ears = box(0.24, 0.03, 0.02)
    let bar = cylinder(0.01, 0.2)
    let post = box(0.02, 0.1, 0.02)
    let ring = box(0.1, 0.02, 0.1)
""" + take("blend(") + """    part("head", head)
    part("grip", grip.shift([0.4, 0.0, 0.0]))
    part("filter", filter.shift([0.8, 0.0, 0.0]))
"""), 3),
        ("varied", model(take("vary:") + """    let size = if mossy { tall } else { 0.5 * tall }
    part("stone", box(0.1 + 0.01 * form.to_f64(), size, 0.3))
"""), 1),
        ("levels", inside + take("error: mm(") + "}", 3),
        ("mapped", inside + take("shell: true") + "}", 3),
    ]
    assert not left, ("these examples are in no recipe of this test", left)
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "authoring-docs-") as directory:
        run(options.engine.resolve(), directory)
