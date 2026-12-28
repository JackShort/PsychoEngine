"""Read the same modeler guides as an author and build their actual Venom programs."""
from argparse import ArgumentParser
from pathlib import Path
import re

from model_authoring import Client, root, workplace


def blocks(text):
    return re.findall(r"```venom\n([\s\S]+?)```", text)


def wrapper(code):
    return "pub fn model() needs { Recipe } {\n" + code.rstrip() + "\n}\n"


def run(engine, out, select):
    client = Client(engine, out / "state")
    folder = out / "project"
    client("project.create", template="blank", id="guides", path=str(folder), requestKey="create")
    session = client("session.open", project=str(folder), branch="main", requestKey="open")
    client.session = session["session"]

    def guide(subtopic):
        return client("guide", topic="model " + subtopic)["guide"]

    assert guide("example") == guide("examples")
    assert client("guide", topic=" Model/ReAcH ")["guide"] == guide("reach")
    assert client("guide", topic="fluid.smoke")["guide"] == client("guide", topic="fluid smoke")["guide"]
    assert client("search", query="trigger a door")["matches"][0]["name"] == "recipe.trigger-door"
    sources = {}
    for topic in ("api", "edges", "reach", "linkage", "shading", "coats", "layers"):
        sources[topic], = blocks(guide(topic))
    sources["creatures"] = wrapper("".join(blocks(guide("creatures"))))
    sources["library"], library = blocks(guide("library"))
    sources["levels"] = wrapper('part("ball", sphere(0.2, segments: 48))\n' + blocks(guide("levels"))[0])
    examples = sorted((root / "plugins/modeler/recipes").glob("*.venom"))
    assert len(examples) == 17
    for example in examples:
        code = guide("example " + example.stem)
        assert code == example.read_text(), example.name
        sources[example.stem] = code
    chosen = set(select or sources)
    assert chosen <= sources.keys(), chosen - sources.keys()
    errors = {}
    for name, source in sources.items():
        if name not in chosen:
            continue
        (out / (name + ".venom")).write_text(source)
        try:
            model = client("model.build", base=session["revision"], dryRun=True, source=source, id="sample",
                           quality="draft", views=[])
            print(name, model["triangles"], model["size"], model["partCount"], flush=True)
            assert model["triangles"] > 0 and model["partCount"] > 0
            assert min(model["size"]) > 0
            if name == "library":
                (folder / "fence.venom").write_text(library)
                post = client("model.parts", path="fence.venom", entry="post", params={"height": 2.1}, views=[])
                assert post["size"] == [0.09, 2.1, 0.09], post
            assert client("session.attach")["revision"] == session["revision"]
        except Exception as exc:
            print("FAILED", name, str(exc)[:640], flush=True)
            errors[name] = str(exc)
    assert not errors, errors


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--only", nargs="+")
    args = parser.parse_args()
    with workplace(args.out, "model-guides-") as folder:
        run(args.engine.resolve(), folder, args.only)
