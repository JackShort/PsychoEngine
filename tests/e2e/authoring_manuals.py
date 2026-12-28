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
    program, = blocks("kits")
    before = head()
    ack = c("script.run", source=program, requestKey="apply-line")
    assert ack["result"]["revision"] == head() != before, ack
    rows = c("scene.query", component="Driver")["rows"]
    assert len(rows) == 3 and all("cadence.Clock" in row["components"]["Driver"]["components"] for row in rows), rows
    print("Cadence placed three clocks.")
    fire, = blocks("fluid-studio")
    recipe = c("fluid.build", source=fire, id="campfire", base=head(), dryRun=True)
    assert recipe["params"] == {"size": .2}, recipe
    print("Campfire defaults verified.")
    plain, pull, fur, levels, maps = blocks("modeler")
    handle = plain[:plain.index("    let knob")] + pull + "\n}\n"
    coat = """pub fn model() needs { Recipe } {
    let skin = sphere(0.04)
    let eyes = box(0.05, 0.01, 0.05).shift([0.0, 0.0, -0.03])
""" + fur + "\n}\n"
    for tag, body, parts in (
        ("cupboard", plain, 3), ("handle", handle, 3), ("coat", coat, 1),
        ("levels", plain.rstrip()[:-1] + levels + "}", 3),
        ("mapped", plain.rstrip()[:-1] + maps + "}", 3),
    ):
        result = c("model.build", base=head(), id=tag, dryRun=True, views=[], source=body, quality="draft")
        assert result["partCount"] == parts and result["triangles"] > 0, result
        print(tag, result["triangles"], result["size"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "authoring-docs-") as directory:
        run(options.engine.resolve(), directory)
