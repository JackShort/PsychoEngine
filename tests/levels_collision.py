"""Agent-authored static collision across neighboring cell boundaries."""
from copy import deepcopy
import json
import os
from math import isclose
from pathlib import Path

from engine_fixture import fixture


RAY = dict(type="ray", origin=[5.25,2.4,.25], direction=[1,0,0], distance=20, filter={"mask":2})
GOAL = [9.75,1.5,.25]


def author(p):
    c = p.call
    source = Path(__file__).with_name("fixtures").joinpath("levels_collision.psy").read_text()
    result = c("script.run", source=source, requestKey="bridge")["result"]
    rev, table = result["revision"], result["table"]
    scenes = {row["id"]:row for row in table["scenes"]}
    catalog = p.mcp("level.inspect", source=True)
    assert scenes == {row["id"]:row for row in catalog["scenes"]}
    source = catalog["source"]
    assert table["cells"]["collision"] == dict(tags=["bridge"], margin=3, limit=2,
                                                maxTriangles=2, maxVertices=4)
    west, east = [scenes[k]["collisionWindow"] for k in ("west","east")]
    assert (west["local"],west["borrowed"],west["vertices"],west["triangles"],west["meshBytes"]) == (1,2,4,2,60)
    assert (east["local"],east["borrowed"],east["vertices"],east["triangles"]) == (3,1,0,0)
    mesh, wall = west["sample"]
    assert mesh["id"] == "deckR" and mesh["shape"] == "mesh" and mesh["owner"] == "east"
    assert wall["id"] == "wall" and wall["layer"] == 2
    assert wall["bounds"][0][0] == 10.875 < 11 < wall["translation"][0]
    assert east["sample"][0]["id"] == "deckL" and east["sample"][0]["translation"][0] == -9.5
    assert scenes["west"]["standins"]["sample"] == {"deckR":"east","wall":"east","far":"east"}
    assert scenes["west"]["bodies"] == 3
    assert {row["id"] for row in c("level.members", id="west")["rows"]} == {"camera","hero","probe","deckL"}
    # Static casts see borrowed solids. Origin selection only sees the local scene.
    region = dict(type="region", bounds=[-40,-40,-40,40,40,40])
    ray, selected = c("geometry.query", level="west", items=[RAY, region])["rows"]
    assert [h["id"] for h in ray["hits"]] == ["wall"] and ray["hits"][0]["distance"] == 5.625
    assert {h["id"] for h in selected["hits"]} == {"camera","hero","probe","deckL"}
    ticket = p.mcp("navigation.route", level="west", actor="hero", to=GOAL)["ticket"]
    back = c("navigation.route", level="east", **{"from":[-6.25,1.5,.25],"to":[-10.75,1.5,.25]})
    assert back["reachable"] and back["meshRevision"] != ticket["meshRevision"]
    blocked = c("navigation.route", level="west", actor="hero", to=[13.25,1.5,.25])
    assert not blocked["reachable"] and blocked["reason"] == "disconnected"
    proof = c("navigation.prove", level="west", actor="hero", goal={"to":GOAL,"speed":3}, ticks=140, stride=15)
    assert proof["controllerVerified"] and proof["arrived"] and proof["supports"] == ["deckL","deckR"]
    assert proof["distance"] == 4.5 and proof["blockedTicks"] == proof["unsupportedTicks"] == proof["maxPenetration"] == 0
    stats = {k:proof[k] for k in ("duration","distance","supports","unsupportedTicks","maxPenetration")}
    return rev, source, scenes, ticket, dict(window=west, route=stats)

def controls(p, rev, source, scenes):
    c = p.call
    for change, reject in [
        ({"tags":["travel"]},"cannot select shared root"),
        ({"margin":17},"margin 0"),
        ({"limit":1},"2/1 bodies"),
        ({"maxTriangles":1},"2/1 triangles"),
        ({"maxVertices":3},"4/3 vertices"),
    ]:
        spec = deepcopy(source)
        spec["cells"]["collision"].update(change)
        c("level.configure", base=rev, value=spec, dryRun=True, reject=reject)
    sensor = dict(op="set", entity="wall", component="Body", field="sensor", value=True)
    c("scene.patch", base=rev, ops=[sensor], dryRun=True, reject="enabled static solid")
    assert c("session.attach")["revision"] == rev

    def undo(edit):
        return c("revision.revert", base=edit, revision=edit, requestKey="undo-"+edit)["revision"]

    # A changed body affects physics and routes in both packages. Paint only
    # invalidates geometry presentation, even with collision on the same tag.
    for component, field, value, expected in [
        ("Body","friction",.12,{"collision","navigation"}),
        ("Visual","color","#554433",{"visual"}),
    ]:
        patch = dict(op="set", entity="wall", component=component, field=field, value=value)
        edit = c("scene.patch", base=rev, ops=[patch], requestKey=field)["revision"]
        for row in c("level.inspect", revision=edit)["scenes"]:
            old = scenes[row["id"]]["dependencies"]
            assert {k for k,v in row["dependencies"].items() if v != old[k]} == expected
        rev = undo(edit)

    # Same visual neighbors, collision disabled.
    spec = deepcopy(source)
    del spec["cells"]["collision"]
    edit = c("level.configure", base=rev, value=spec, requestKey="off")["revision"]
    row = c("level.inspect", id="west")["scenes"][0]
    assert row["standins"] == scenes["west"]["standins"] and "collisionWindow" not in row
    assert not c("geometry.query", level="west", items=[RAY])["rows"][0]["hits"]
    assert c("navigation.route", level="west", actor="hero", to=GOAL)["reason"] == "targetOffMesh"
    rev = undo(edit)

    # A local attempt to turn off a bridge piece is atomic.
    script = 'return {step(f){f.state.edited=true;return {actors:{deckL:{enabled:false}}}}}'
    edit = c("scene.patch", base=rev, ops=[dict(op="script.set",id="game",source=script)],
             requestKey="disable")["revision"]
    start = c("run.start", revision=edit, seat=0, requestKey="pause")
    r = c("run.step", run=start["run"], expectedTick=0, ticks=1, requestKey="invalid")
    assert r["tick"] == 0 and "immutable cell collision" in r["error"] and r["digest"] == start["digest"]
    assert c("play.actors", run=start["run"], id="deckL")["rows"][0]["enabled"]
    return undo(edit)


def cross(p, rev, ticket):
    c = p.call
    init = c("run.start", revision=rev, seat=0, requestKey="travel")
    run, digests = init["run"], {}

    def step(start, at, key):
        result = c("run.step", run=run, expectedTick=start, ticks=at-start, requestKey=key)
        assert result["tick"] == at, result.get("error")
        assert digests.setdefault(at, result["digest"]) == result["digest"]
        return c("play.inspect", run=run)

    physical = p.mcp("physics.query", run=run, query=RAY)
    assert [row["id"] for row in physical["hits"]] == ["wall"]
    actors = c("play.actors", run=run)["rows"]
    assert {row["id"] for row in actors} == {"hero","probe","deckL"}
    first = step(0,119,"wall")
    info = first["level"]
    assert info["id"] == "west" and info["pending"]["at"] == 121
    wall = info["refs"]["wall"]
    assert wall["status"] == "unloaded" and wall["handle"] is None
    assert wall["collision"] == dict(owner="east", borrowed=True)
    assert "collision" not in info["refs"]["far"]
    assert info["cell"]["focus"]["cell"] == [2000000001,0,-1900000000]
    assert info["cell"]["origin"] == [2000000000,0,-1900000000]
    hero = c("play.actors", run=run, id="hero")["rows"][0]
    assert hero["grounded"] and hero["support"] == "deckR" and hero["movement"]["blocked"]
    preview = first["state"]["proof"]["initial"]
    assert preview["ray"] == preview["sweep"] == ["wall"] and "wall" in preview["slide"]
    assert preview["blocked"] and not preview["member"] and preview["status"] == "unloaded"

    def resume(at):
        save = c("run.snapshot", run=run, expectedTick=at, requestKey=f"save-{at}")["snapshot"]
        scene = step(at,at+2,f"enter-{at}")
        c("run.restore", run=run, snapshot=save, expectedTick=at+2, requestKey=f"load-{at}")
        assert step(at,at+2,f"repeat-{at}") == scene
        for actor in ("hero","probe"):
            assert scene["level"]["refs"][actor]["handle"] == info["refs"][actor]["handle"]
        return scene["level"]

    east = resume(119)
    assert east["id"] == "east" and east["refs"]["wall"]["status"] == "loaded"
    assert east["refs"]["wall"]["collision"] == dict(owner="east",borrowed=False)
    assert east["refs"]["deckL"]["collision"] == dict(owner="west",borrowed=True)
    stale = c("navigation.query", run=run, query=dict(type="routeCheck",ticket=ticket))
    assert not stale["valid"] and stale["reason"] == "meshChanged"
    back = step(121,189,"return")["level"]
    assert back["id"] == "east" and back["pending"]["at"] == 191
    assert c("play.actors",run=run,id="hero")["rows"][0]["support"] == "deckL"
    west = resume(189)
    assert west["id"] == "west" and west["refs"]["wall"] == wall
    assert west["refs"]["deckL"]["handle"] != info["refs"]["deckL"]["handle"]
    proof = step(191,240,"home")["state"]["proof"]
    assert 0 < proof["maxStep"] < .05001 and proof["unsupported"] == 0
    assert proof["blocked"] >= 10 and proof["over"] == "deckR"
    assert isclose(proof["stop"], 10.575, abs_tol=.001) and isclose(proof["x"], 5.225, abs_tol=.001)
    assert (proof["begin"],proof["end"]) == (1,0) and proof["stay"] >= 210
    entries = proof["entries"]
    assert [(e["tick"],e["id"],e["ground"],e["near"]) for e in entries] == [
        (121,"east","deckR","loaded"),(191,"west","deckL","unloaded")]
    assert all(e["phase"] == "stay" and e["resting"] == "deckR" for e in entries)
    assert [e["point"] for e in entries] == [-6.75,9.25]
    assert all(e["asleep"] and e["report"] == e["local"] for e in entries)
    assert all(x < 0 for _,x in entries[0]["hits"]) and all(x > 0 for _,x in entries[1]["hits"])
    assert "wall" in [id for id,_ in entries[0]["hits"]]
    return run, digests, proof


def exercise(p, browser):
    rev, source, scenes, ticket, evidence = author(p)
    rev = controls(p, rev, source, scenes)
    run, digests, proof = cross(p, rev, ticket)
    evidence.update(revision=rev, digests=digests, proof=proof)
    if p.client:
        p.export(rev)
        evidence.update(build=p.build, ledger=p.compare(run))
        evidence["wasm"] = json.loads(p.node("levels_collision.mjs", p.base, json.dumps(digests)))
    if browser:
        evidence["browser"] = json.loads(p.node("levels_collision_browser.mjs", p.dist,
                                                 scenes["east"]["folder"], json.dumps(proof),
                                                 os.environ.get("CELLS_COLLISION_REPORT", "")))
    return evidence


if __name__ == "__main__":
    with fixture("levels-collision") as (project,browser):
        report = json.dumps(exercise(project,browser),indent=2)
        if out := os.environ.get("CELLS_COLLISION_REPORT"):
            folder = Path(out)
            folder.mkdir(parents=True, exist_ok=True)
            (folder/"report.json").write_text(report+"\n")
        print(report)

