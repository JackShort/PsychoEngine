"""Exercise the parts shelf through ordinary project sessions and real recipe builds."""
import argparse
import json
from pathlib import Path
import struct

from model_authoring import Client, refused, root, workplace


def recipe(body):
    return 'pub fn model() needs { Recipe } {\n' + body + '\n}'


def brackets(version="1.0.0", depth=0.02):
    return f"""// library {{"id":"brackets","type":"Brackets","version":"{version}","license":"MIT","about":"Shelf brackets"}}
@derive(Copy)
pub struct Brackets {{}}

// entry {{"name":"arm","about":"A plain arm","tags":["shelf"],"params":{{"length":{{"value":0.2,"min":0.05,"max":0.6}}}}}}
pub struct ArmOptions {{ length: f64 = 0.2 }}
pub fn Brackets.arm(_b: Brackets, o: ArmOptions = ArmOptions {{}}) -> Shape needs {{ Recipe }} {{
    box(0.02, {depth}, o.length)
}}
// end

// entry {{"name":"pin","about":"A pin to hang things on"}}
pub fn Brackets.pin(_b: Brackets) -> Shape needs {{ Recipe }} {{
    let bits = use("stock@1")
    bits.bolt(length: 0.05).turn(.X, 90.0)
}}
// end
"""


def assembly(length=0.3):
    return recipe(f"""    let rack = use("brackets@1")
    part("arm", rack.arm(length: {length}))
    part("pin", rack.pin().shift([0.0, 0.0, -0.15]), parent: "arm", touches: ["arm"])""")


def single(method):
    return recipe(f'    part("arm", use("brackets@1").{method}())')


def tiny(name, method, body, version="1.0.0"):
    receiver = name.title()
    return f"""// library {{"id":"{name}","type":"{receiver}","version":"{version}","license":"MIT"}}
@derive(Copy)
pub struct {receiver} {{}}
// entry {{"name":"{method}","about":"A {method}"}}
pub fn {receiver}.{method}(_s: {receiver}) -> Shape needs {{ Recipe }} {{
    {body}
}}
// end
"""


class Shelf:
    def __init__(self, home, engine, name):
        self.project = home / name
        self.c = c = Client(engine, home / (name + "-state"))
        c("project.create", id=name, template="blank", path=str(self.project), requestKey="new")
        c.session = c("session.open", project=str(self.project), branch="main", requestKey="open")["session"]
        self.serial = 0

    def head(self):
        return self.c("session.attach")["revision"]

    def edit(self, op, **kw):
        self.serial += 1
        return self.c(op, requestKey=f"step-{self.serial}", base=self.head(), **kw)

    def write(self, source, name="brackets"):
        path = self.project / "parts" / (name + ".venom")
        path.parent.mkdir(exist_ok=True)
        path.write_text(source)
        return path.relative_to(self.project).as_posix()

    def install(self, source, name="brackets"):
        return self.edit("kit.apply", path=self.write(source, name))

    def make(self, **kw):
        return self.edit("model.build", id="shelf", quality="draft", views=[], **kw)

    def inspect(self, **kw):
        return self.c("model.inspect", id="shelf", views=[], **kw)

    def record(self):
        self.edit("workspace.sync")
        file = self.project / "assets" / "shelf.asset.json"
        return json.loads(file.read_text())["settings"]["modeler"]

    def depth(self, **kw):
        section = self.inspect(section={"axis": "z", "at": 0}, **kw)
        return max(section["cut"][0]["size"])


def picture(response):
    data = Path(response["previews"][0]).read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n" and len(data) > 1024
    return data


def catalog(out, engine):
    lab = Shelf(out, engine, "catalog")
    c = lab.c
    all_parts = c("model.parts")
    assert all_parts["libraries"][0]["library"] == "stock@1.0.0"
    assert len(all_parts["rows"]) == 24
    assert struct.unpack(">II", picture(all_parts)[16:24]) == (1008, 672)
    for query, first in (("hinge", "hinge"), ("door handle", "handle"), ("turns down", "lever"), ("wheels", "wheel")):
        assert c("model.parts", query=query, views=[])["rows"][0]["entry"] == "stock." + first
    assert c("model.parts", query="spaceship")["total"] == 0
    page = c("model.parts", limit=2, views=[])
    assert page["truncated"] and page["total"] == 24
    more = c("model.parts", limit=3, views=[], cursor=page["cursor"])
    assert page["rows"] + more["rows"] == all_parts["rows"][:5]
    refused(lambda: c("model.parts", query="hinge", views=[], cursor=page["cursor"]), "cursor_expired")
    door = c("model.parts", entry="stock.door", params={"width": 1.1}, source=True)
    assert door["pieces"][0] == {"piece": "leaf", "joint": "hinge"}
    assert door["size"][0] == 1.1 and door["params"]["width"]["value"] == 0.9
    assert struct.unpack(">II", picture(door)[16:24]) == (1204, 802)
    assert "door" in door["source"] and "lever" in door["source"]
    assert "valve" not in door["source"]
    for key, value, error in (("length", -1, "out_of_range"), ("sizez", 1, "unknown_option"),
                              ("head", "machine", "unknown_value"), ("metal", "brass", "unknown_material")):
        refused(lambda: c("model.parts", entry="bolt", views=[], params={key: value}), error)
    refused(lambda: c("model.parts", entry="dor", views=[]), "unknown_entry")
    bolt = c("model.parts", entry="bolt", params=dict(length=0.05, size=0.012, head="socket", washer=True), views=[])
    assert bolt["triangles"] == 980 and bolt["size"] == [0.0276, 0.06392, 0.0276]
    built = lab.make(source=recipe(bolt["use"]))
    assert built["triangles"] == bolt["triangles"] and built["libraries"] == {"stock": "1.0.0"}
    print("all stock entries, ranked queries, pagination, errors, complete gallery and executable snippet passed")


def pinned(out, engine):
    lab = Shelf(out, engine, "pinned")
    file = lab.write(brackets())
    draft = lab.c("model.parts", path=file, entry="arm", params={"length": 0.4}, views=[])
    assert draft["size"] == [0.02, 0.02, 0.4], draft
    refused(lambda: lab.make(source=single("arm")), "unknown_library")
    assert lab.install(brackets())["details"]["models"] == ["arm", "pin"]
    built = lab.make(source=assembly())
    versions = {"brackets": "1.0.0", "stock": "1.0.0"}
    assert built["libraries"] == versions, built
    first = lab.head()
    kept = lab.record()["libraries"]
    assert "fn Stock.bolt(" in kept["stock"]["source"] and "fn Stock.door(" not in kept["stock"]["source"]
    metadata = lab.inspect(what="recipe")
    assert metadata["source"] == assembly()
    assert metadata["libraries"] == {k: {"version": v, "license": "MIT"} for k, v in versions.items()}
    lab.install(brackets("1.1.0", 0.05))
    again = lab.make()
    assert not again["changes"]["changed"] and "brackets 1.1.0 is available" in again["notices"][0], again
    assert lab.depth() == 0.02
    moved = lab.make(update=["brackets"])
    assert "arm" in moved["changes"]["changed"] and lab.depth() == 0.05
    assert lab.depth(revision=first) == 0.02
    lab.edit("kit.remove", id="brackets")
    assert lab.depth() == 0.05
    assert lab.make(source=assembly(0.25))["libraries"]["brackets"] == "1.1.0"
    print("draft sampling, transitive pins, update, revision reads, kit removal and later edits passed")


def upgrade(out, engine):
    lab = Shelf(out, engine, "upgrade")
    lab.install(brackets())
    lab.make(source=single("arm"))
    lab.make(source=single("pin"), dryRun=True)
    lab.install(brackets("1.1.0", 0.05))
    refused(lambda: lab.make(source=single("pin")), "unknown_entry")
    assert lab.make(source=single("pin"), update=True)["libraries"]["brackets"] == "1.1.0"
    print("requesting an unpinned entry from an updated kit requires an explicit upgrade")


def bundle(out, engine):
    a = Shelf(out, engine, "fromproject")
    b = Shelf(out, engine, "toproject")
    a.install(brackets())
    data = a.c("kit.bundle", id="brackets")
    b.edit("kit.apply", **{k: data[k] for k in ("manifest", "digest", "dependencies")})
    b.make(source=single("arm"))
    before = b.head()
    next_version = brackets("1.1.0")
    for source, error in ((brackets("1.1.0", 0.0), "out_of_range"),
                          (next_version.replace("stock@1", "stock@9"), "library_version"),
                          (next_version.replace(',"license":"MIT"', ''), "missing_argument")):
        refused(lambda: b.install(source), error)
        assert b.head() == before
    lie = data["manifest"] | {"version": "2.0.0"}
    refused(lambda: b.edit("kit.apply", manifest=lie), "must match")
    assert b.head() == before
    print("kit transfer and atomic refusal of invalid geometry, dependencies, rights and versions passed")


def dependencies(out, engine):
    lab = Shelf(out, engine, "transitive")
    lab.install(tiny("low", "peg", "box(0.1, 0.1, 0.1)"), "low")
    lab.install(tiny("high", "post", 'use("low@1").peg()'), "high")
    data = lab.c("kit.bundle", id="high")
    assert [d["manifest"]["id"] for d in data["dependencies"]] == ["low"]
    first = picture(lab.c("model.parts", library="high"))
    assert first == picture(lab.c("model.parts", library="high"))
    lab.install(tiny("low", "peg", "sphere(0.3)", "1.0.1"), "low")
    assert first != picture(lab.c("model.parts", library="high"))
    print("the gallery reflects upgrades of a transitive dependency and is repeatable on unchanged input")


def main():
    cases = {f.__name__: f for f in (catalog, pinned, upgrade, bundle, dependencies)}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--only", choices=cases)
    args = parser.parse_args()
    with workplace(args.out, "model-parts-") as out:
        for key, case in cases.items():
            if not args.only or args.only == key:
                case(out, args.engine.resolve())


if __name__ == "__main__":
    main()
