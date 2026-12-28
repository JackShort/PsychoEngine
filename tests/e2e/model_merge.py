"""Run conflicting and independent Modeler builds through actual branch sessions."""
import argparse
import json
import math
from pathlib import Path
import struct
import zlib

from model_authoring import Client, refused, root, workplace


def cabinet(*, width=0.6, knob=0.015, back=0.02, top=0.02, leaf=0.02, stop=100.0,
            shelf=False, omit=False, latch=False, lift=0.4, badge=None):
    decal = ''
    if badge:
        at = '[0.0, 0.81, 0.0], UP' if badge == 'top' else '[0.0, 0.4, 0.18], FRONT'
        decal = f', decals: [picture("badge.png", spot({at}), 0.1)]'
    source = f"""pub fn model() needs {{ Recipe }} {{
    let w = param("width", {width}, min: 0.3, max: 1.2)
    let oak = material("oak", .Wood)
    let brass = material("brass", .Brass)
    part("top", box(w, {top}, 0.4).shift([0.0, 0.8, 0.0]).paint(oak){decal if badge == 'top' else ''})
    part("back", box(w, 0.78, {back}).shift([0.0, 0.4, 0.19]).paint(oak), parent: "top"{decal if badge == 'back' else ''})
"""
    if not omit:
        source += f"""    let door = box(w - 0.01, 0.76, {leaf}).shift([0.0, 0.4, -0.2]).paint(oak)
    part("door", door, parent: "top", joint: hinge(UP, point([-w / 2.0, 0.4, -0.19]), limits: [0.0, {stop}]))
    part("knob", sphere({knob}).shift([w / 2.0 - 0.06, {lift}, -0.22]).paint(brass), parent: "door")
"""
        if latch:
            source += '    part("latch", box(0.1, 0.05, 0.01).shift([0.2, 0.3, -0.215]), parent: "door")\n'
    if shelf:
        source += '    part("shelf", box(w - 0.02, 0.02, 0.3).shift([0.0, 0.5, 0.0]), parent: "back")\n'
    return source + """    part("foot", cylinder(0.02, 0.05).shift([-0.2, -0.015, 0.0]), parent: "back")
    finish(FinishMore { atlas: 256u32 })
}"""


def head(client):
    return client("session.attach")["revision"]


def change(client, key, **args):
    return client("model.build", base=head(client), id="cabinet", views=[], quality="draft",
                  requestKey=key, **args)


class Pair:
    def __init__(self, out, engine, name, place=False, before_fork=None):
        self.out = out
        self.folder = out / name
        self.name = name
        self.ours = a = Client(engine, out / f"{name}-state-a")
        a("project.create", id=name, template="blank", path=str(self.folder), requestKey="create")
        a.session = a("session.open", project=str(self.folder), branch="main", requestKey="open")["session"]
        change(a, "base", source=cabinet(), **({"place": {"as": "cab", "at": [0, 0.1, 2]}} if place else {}))
        if before_fork:
            before_fork(a)
        self.common = head(a)
        a("branch.fork", name="peer", revision=self.common, requestKey="fork")
        self.theirs = b = Client(engine, out / f"{name}-state-b")
        b.session = b("session.open", project=str(self.folder), branch="peer", requestKey="another")["session"]
        assert self.common == head(b)
        self.place = {"place": {"as": "cab"}} if place else {}

    def edit(self, ours, theirs, **rights):
        change(self.ours, "ours", source=cabinet(**ours), **self.place)
        change(self.theirs, "theirs", source=cabinet(**theirs), **self.place, **rights)

    def merge(self, key, **more):
        ack = self.ours("branch.merge", base=head(self.ours), requestKey=key, **{"from": "peer", **more})
        (self.out / f"{self.name}-{key}.json").write_text(json.dumps(ack, indent=2))
        assert ack["details"]["common"] == self.common
        return ack["details"]["models"]["cabinet"]

    def record(self):
        self.ours("workspace.sync", base=head(self.ours), requestKey="write")
        asset = json.loads((self.folder / "assets/cabinet.asset.json").read_text())
        return asset, asset["settings"]["modeler"]

    def check(self):
        before = head(self.ours)
        again = change(self.ours, "again")
        assert head(self.ours) == before and again.get("unchanged"), again


def dimensions(rec, part):
    item, = [p for p in rec["parts"] if p["name"] == part]
    return [round(b - a, 4) for a, b in zip(item["min"], item["max"])]


def independent(out, engine):
    p = Pair(out, engine, "separate")
    p.edit(dict(knob=0.02), dict(back=0.03, shelf=True))
    report = p.merge("join")
    assert report["ours"] == ["knob"] and report["theirs"] == ["back", "shelf"], report
    assert "kept" not in report
    _, rec = p.record()
    assert dimensions(rec, "knob")[0] == 0.04 and dimensions(rec, "back")[2] == 0.03
    assert dimensions(rec, "shelf")[0] == 0.58
    assert all(t in rec["source"] for t in ("sphere(0.02)", "0.78, 0.03", '"shelf"'))
    p.check()
    print("independent edits and a new part survive in the merged source")


def choices(out, engine):
    p = Pair(out, engine, "choose")
    p.edit(dict(knob=0.02, top=0.03), dict(knob=0.01))
    before = head(p.ours)
    refused(lambda: p.merge("conflict"), "knob")
    refused(lambda: p.merge("wrong", choose={"cabinet": {"nob": "ours"}}), "unknown_item")
    refused(lambda: p.merge("other", choose={"cupboard": "ours"}), "unknown_merged model")
    refused(lambda: p.merge("malformed", choose={"cabinet": {"knob": "mine"}}), "bad_choice")
    assert head(p.ours) == before
    report = p.merge("join", choose={"cabinet": {"knob": "theirs"}})
    assert report["theirs"] == ["knob"], report
    _, rec = p.record()
    assert dimensions(rec, "knob")[0] == 0.02 and dimensions(rec, "top")[1] == 0.03
    assert "sphere(0.01)" in rec["source"]
    p.check()
    print("conflicts, no-write refusals, diagnostics and item choices passed")


def together(out, engine):
    p = Pair(out, engine, "together", place=True)
    p.edit(dict(stop=60.0), dict(leaf=0.03, knob=0.03))
    before = head(p.ours)
    dry = p.merge("preview", dryRun=True)
    assert head(p.ours) == before
    report = p.merge("join")
    assert dry == report and report["combined"] == ["door"] and report["placed"] == "cab", report
    _, rec = p.record()
    assert dimensions(rec, "door")[2] == 0.03
    game = json.loads((p.folder / "game.json").read_text())
    door, = [j for j in game["play"]["physics"]["joints"] if j["id"] == "cab.door"]
    assert abs(door["kind"]["limits"][1] - math.pi / 3) < 0.001
    p.check()
    print("one part combines limits and shape, updates placement and matches dry run")


def params(out, engine):
    p = Pair(out, engine, "params")
    p.edit(dict(width=0.8), dict(shelf=True))
    report = p.merge("join")
    assert report["combined"] == ["shelf"], report
    _, rec = p.record()
    assert dimensions(rec, "top")[0] == 0.8 and dimensions(rec, "shelf")[0] == 0.78
    p.check()
    print("shared parameter changes reach a new part from the other branch")


def rights(out, engine):
    p = Pair(out, engine, "rights")
    p.edit(dict(knob=0.03), dict(back=0.03), license="Proprietary", distribute=False)
    p.merge("join")
    asset, rec = p.record()
    assert not asset["distribute"] and asset["license"] == "Proprietary"
    assert dimensions(rec, "knob")[0] == 0.06
    p.check()
    print("a changed license and distribution restrictions survive")


def dependencies(out, engine):
    p = Pair(out, engine, "depends")
    p.edit(dict(omit=True), dict(latch=True))
    refused(lambda: p.merge("conflict"), "door")
    report = p.merge("join", choose={"cabinet": {"door": "ours"}})
    assert report["dropped"] == ["latch"], report
    _, rec = p.record()
    assert not {"door", "latch", "knob"}.intersection(t["name"] for t in rec["parts"])
    p.check()
    print("new children under a deleted parent require a decision")


def revert(out, engine):
    p = Pair(out, engine, "undo")
    a = p.ours
    change(a, "wider", source=cabinet(knob=0.03), license="CC0-1.0")
    undo = head(a)
    change(a, "later", source=cabinet(knob=0.03, back=0.03), distribute=False)
    prior = head(a)
    preview = a("revision.revert", revision=undo, base=prior, dryRun=True)
    assert head(a) == prior and preview["details"]["reverted"] == undo
    done = a("revision.revert", revision=undo, base=prior, requestKey="restore")
    assert done["tree"] == preview["tree"] and done["revision"] == head(a)
    asset, rec = p.record()
    assert dimensions(rec, "knob")[0] == 0.03 and dimensions(rec, "back")[2] == 0.03
    assert not asset["distribute"] and asset["license"] == "Original work made for this project"
    p.check()
    change(a, "first", source=cabinet(knob=0.01, back=0.03))
    edit = head(a)
    change(a, "second", source=cabinet(knob=0.02, back=0.03))
    now = head(a)
    refused(lambda: a("revision.revert", revision=edit, base=now, requestKey="no"), done["revision"])
    assert head(a) == now
    print("revert restores the old part and license, retaining later shape and distribution changes")


def staging(out, engine):
    p = Pair(out, engine, "stage")
    a = p.ours
    change(a, "dimension", params={"width": 0.9})
    change(p.theirs, "knob", source=cabinet(knob=0.02))
    prior = head(a)
    other = head(p.theirs)
    stage = a("branch.merge", revision=other, base=prior, requestKey="stage", stage=True)
    again = a("branch.merge", revision=other, base=prior, requestKey="stage", stage=True)
    assert stage["stageId"] == again["stageId"] and prior == head(a)
    dry = a("tx.commit", base=prior, stageId=stage["stageId"], dryRun=True)
    assert dry["tree"] == stage["tree"] and head(a) == prior
    done = a("tx.commit", base=prior, stageId=stage["stageId"], requestKey="commit")
    assert done["merged"] == other and done["revision"] == head(a)
    assert done["tree"] == stage["tree"] and done["details"]["stageId"] == stage["stageId"]
    _, rec = p.record()
    assert dimensions(rec, "top")[0] == 0.9 and dimensions(rec, "knob")[0] == 0.04
    knob, = [t for t in rec["parts"] if t["name"] == "knob"]
    assert abs((knob["min"][0] + knob["max"][0]) * 0.5 - 0.39) < 0.00001
    p.check()
    print("a staged merge keeps both parents and applies its parameter to the other side's part")


def manual(out, engine):
    p = Pair(out, engine, "manual", place=True)
    p.edit(dict(knob=0.03), dict(stop=60.0))

    def adjust(c, key, props):
        ops = [dict(op="set", entity=e, component=k, field=f, value=v) for e, k, f, v in props]
        c("scene.patch", base=head(c), ops=ops, requestKey=key)

    adjust(p.ours, "mass", [("cab.door", "Body", "mass", 4), ("cab", "Visual", "castsShadow", False)])
    adjust(p.theirs, "grip", [("cab.door", "Body", "friction", 0.1)])
    assert p.merge("join")["placed"] == "cab"

    def verify(key):
        p.ours("workspace.sync", base=head(p.ours), requestKey=key)
        scene = json.loads((p.folder / "scenes/main.scene.json").read_text())
        components = {e["id"]: e["components"] for e in scene["entities"]}
        door = components["cab.door"]["Body"]
        assert door["mass"] == 4 and math.isclose(door["friction"], 0.1, abs_tol=1e-6)
        assert not components["cab"]["Visual"]["castsShadow"]

    verify("first")
    change(p.ours, "new", source=cabinet(stop=60.0, knob=0.02), **p.place)
    verify("second")
    print("hand-tuned mass, friction and shadow behavior survive merging and the next placement")


def pictures(out, engine):
    def pixels(red):
        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

        header = struct.pack(">IIBBBBB", 8, 8, 8, 6, 0, 0, 0)
        rows = (bytes([0]) + bytes([red, 40, 40, 255]) * 8) * 8
        return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")

    p = Pair(out, engine, "pictures")
    path = p.folder / "badge.png"
    originals = {pixels(200), pixels(90)}
    path.write_bytes(pixels(200))
    change(p.ours, "red", source=cabinet(badge="back"))
    path.write_bytes(pixels(90))
    same = change(p.ours, "reread")
    assert same.get("unchanged") and "changed since" in str(same["notices"]), same
    change(p.theirs, "dark", source=cabinet(badge="top"))
    path.unlink()
    p.merge("join")
    _, rec = p.record()
    seen = set(rec["images"].values())
    for piece in rec["kept"].values():
        seen.update(piece.get("images", {}).values())
    assert len(seen) == 2, rec
    assert {(p.folder / "assets/data" / f"{d}.png").read_bytes() for d in seen} == originals
    p.check()
    print("both editions of a decal with one filename survive without the original PNG")


def joints(out, engine):
    def read(c):
        return c("project.inspect")["game"]["play"]["physics"]["joints"]

    def write(c, all_joints, key, *first):
        op = dict(op="game.set", field="play.physics.joints", value=all_joints)
        c("scene.patch", base=head(c), ops=[*first, op], requestKey=key)

    def attach(c):
        ball = {"Transform": {"translation": [9, 1, 9]},
                "Body": {"kind": "dynamic", "shape": {"type": "sphere", "radius": 0.4}, "mass": 70}}
        links = [dict(id=k, a="lamp", b="hook", kind=dict(type="distance", distance=1)) for k in ("rope", "chain")]
        write(c, read(c) + links, "tied", *(dict(op="create", id=k, components=ball) for k in ("lamp", "hook")))

    p = Pair(out, engine, "tied", place=True, before_fork=attach)
    p.edit(dict(knob=0.03), dict(stop=60.0))
    ours = {j["id"]: j for j in read(p.ours)}
    theirs = {j["id"]: j for j in read(p.theirs)}
    ours["rope"]["contacts"] = True
    theirs["rope"]["kind"]["distance"] = 2.5
    del theirs["chain"]
    write(p.ours, list(ours.values()), "contacts")
    write(p.theirs, list(theirs.values()), "length")
    p.merge("join")
    merged = {j["id"]: j for j in read(p.ours)}
    assert set(merged) == {"rope", "cab.door"}
    assert merged["rope"]["contacts"] and merged["rope"]["kind"]["distance"] == 2.5
    assert math.isclose(merged["cab.door"]["kind"]["limits"][1], math.pi / 3, abs_tol=0.001)
    print("manually changed and removed constraints merge alongside regenerated ones")


def main():
    cases = {f.__name__: f for f in (
        independent, choices, together, params, rights, dependencies, revert, staging, manual, pictures, joints,
    )}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--only", choices=cases)
    args = parser.parse_args()
    with workplace(args.out, "model-merge-") as out:
        for name, case in cases.items():
            if not args.only or name == args.only:
                case(out, args.engine.resolve())


if __name__ == "__main__":
    main()
