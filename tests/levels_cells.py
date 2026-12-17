"""Cells, mission clocks and directional streaming through the public agent tools."""
from copy import deepcopy
import json
import os
from pathlib import Path

from engine_fixture import fixture, ROOT


def read(path):
    return (ROOT/"tests/fixtures"/path).read_text()


def author(project):
    c = project.call
    result = c("script.run",source=read("levels_cells.psy"),
               input={"gameplay":read("levels_cells.game.psy")},requestKey="cells")["result"]
    rev = result["revision"]
    layout = c("level.inspect",source=True)
    assert result["table"]["scenes"] == layout["scenes"]
    source = layout["source"]
    scenes = {s["id"]:s for s in layout["scenes"]}
    assert scenes["shore"]["neighbors"] == ["ridge"] and scenes["kiln"]["neighbors"] == []
    assert scenes["ridge"]["origin"] == [2000000001,0,-1900000000]
    assert scenes["ridge"]["tracks"] == ["power"] and scenes["kiln"]["tracks"] == ["delivery"]
    deps = [r["dependencies"] for r in layout["scenes"]]
    assert all(d["navigation"]["configured"] and d["gameplay"]["files"] == ["world.json","orders.psbc"]
               for d in deps)
    assert len({d["navigation"]["sourceDigest"] for d in deps}) == 3
    assert len({d["audio"]["sourceDigest"] for d in deps}) == 1
    assert len({d["visual"]["sourceDigest"] for d in deps}) == 3
    members = project.mcp("level.members",id="ridge")
    assert members["origin"] == scenes["ridge"]["origin"] and members["size"] == 32
    gate = next(v for v in members["rows"] if v["id"]=="gate")
    assert gate["address"]["cell"] == members["origin"]
    assert gate["address"]["local"][0] == -14 and gate["tracks"] == ["power"]
    bad = deepcopy(source)
    bad["cells"]["origins"]["kiln"] = bad["cells"]["origins"]["ridge"]
    c("level.configure",base=rev,value=bad,dryRun=True,reject="unique integer")
    bad = deepcopy(source)
    bad["cells"]["tracks"]["delivery"]["entity"]="hero"
    c("level.configure",base=rev,value=bad,dryRun=True,reject="level-owned entity")
    assert c("session.attach")["revision"] == rev
    patch = dict(op="set",entity="gate",component="Visual",field="color",value="#139CBA")
    paint = c("scene.patch",base=rev,ops=[patch],requestKey="paint")["revision"]
    changed = c("level.inspect")["scenes"]
    for row in changed:
        name = row["id"]
        diff = {key for key,info in row["dependencies"].items()
                if info != scenes[name]["dependencies"][key]}
        assert diff == ({"visual"} if name=="ridge" else set())
    rev = c("revision.revert",base=paint,revision=paint,requestKey="restore-paint")["revision"]
    return rev,scenes

def simulate(project, rev):
    c = project.call
    run = c("run.start",revision=rev,seat=0,requestKey="start")["run"]

    def step(start, stop, key):
        c("run.step",run=run,expectedTick=start,ticks=stop-start,requestKey=key)
        return c("play.inspect",run=run)

    a = step(0,25,"approach")["level"]
    assert a["cell"]["origin"] == [2000000000,0,-1900000000]
    assert a["cell"]["warm"] == "ridge" and a["cell"]["since"] == 16
    assert a["cell"]["focus"]["local"][0] == 13.5625 and not a["pending"]
    assert a["distant"]["delivery"]["updates"] == 0 and a["distant"]["delivery"]["due"] == 57
    assert a["distant"]["power"]["mode"]=="neighbor" and a["distant"]["power"]["updates"]==2
    large = step(25,58,"clock")
    assert large["state"] == {"triggered":57,"offscreen":"unloaded","reward":19}
    assert large["level"]["distant"]["delivery"]["updates"] == 1
    assert {r["id"] for r in c("play.actors",run=run)["rows"]} == {"hero","pier"}
    ready = step(58,61,"crossing")
    assert ready["level"]["pending"]["at"] == 64
    snap = c("run.snapshot",run=run,expectedTick=61,requestKey="save")["snapshot"]
    b = step(61,64,"arrive")
    assert b["state"]["transferred"] == -16.0625 and b["state"]["atEntry"] == 9
    assert b["state"]["priorTick"] == 63
    assert b["level"]["cell"]["focus"]["local"][0] == -16
    assert b["level"]["cell"]["focus"]["cell"] == [2000000001,0,-1900000000]
    assert b["level"]["refs"]["hero"]["handle"] == a["refs"]["hero"]["handle"]
    assert b["level"]["refs"]["pier"]["status"] == "unloaded"
    c("run.restore",run=run,snapshot=snap,expectedTick=64,requestKey="reload")
    assert step(61,64,"cross-again") == b
    paused = step(64,98,"pause")["level"]["distant"]["tide"]
    assert paused["paused"] and paused["value"] == 16 and paused["phase"] == 1
    last = step(98,161,"remote")
    assert last["level"]["id"] == "kiln"
    assert last["level"]["cell"]["focus"]["local"][0] == .375
    assert last["level"]["refs"]["cart"]["status"] == "loaded"
    assert last["level"]["distant"]["tide"]["completedAt"] == 144
    assert last["level"]["distant"]["power"]["due"] == 236
    final = step(161,240,"deadline")
    assert final["level"]["distant"]["power"]["completedAt"] == 236
    proof = {"id":"mission","seat":0,"commands":[],"ticks":240,
             "expect":{"level":"kiln","level/distant/power/completedAt":236,
                       "events/level.trackCompleted":3,"state/reward":19}}
    assert c("route.play",route=proof,revision=rev,requestKey="proof")["verdict"] == "pass"
    return run,final["level"]["distant"]

def exercise(project, graphical):
    rev,scenes = author(project)
    run,clocks = simulate(project,rev)
    report = dict(cells=len(scenes),clocks=clocks)
    out = Path(os.environ.get("CELLS_REPORT",project.temp/"evidence"))
    out.mkdir(parents=True,exist_ok=True)
    if project.client:
        project.export(rev)
        report["ledger"] = project.compare(run)
        cells = json.loads((project.base/"levels.json").read_text())["cells"]
        assert set(cells["shared"]) == {"gameplay","terrain","audio","navigation","collision"}
        for name,package in cells["packages"].items():
            assert package["origin"] == scenes[name]["origin"]
            total = sum((project.base/file).stat().st_size for file in package["foundation"])
            assert total == package["foundationBytes"] <= cells["maxBytes"]
            assert all((project.base/file).is_file() for file in package["detail"])
            assert scenes[name]["dependencies"]["visual"]["foundation"] in package["foundation"]
        report["build"] = project.build
    if graphical:
        report["player"] = json.loads(project.node("levels_cells_browser.mjs",project.dist,
            scenes["ridge"]["folder"],scenes["kiln"]["folder"],out))
    (out/"report.json").write_text(json.dumps(report,indent=2)+"\n")
    return report


if __name__ == "__main__":
    with fixture("cells") as (game,browser):
        print(json.dumps(exercise(game,browser),indent=2))
