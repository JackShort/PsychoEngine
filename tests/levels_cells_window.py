"""Public PS, CLI, MCP and exported-player acceptance of a moving cell window."""
from copy import deepcopy
import json
import os
from pathlib import Path

from engine_fixture import fixture
from levels_cells import read, simulate


def author(project):
    call = project.call
    made = call("script.run", source=read("levels_cells.psy"), requestKey="window",
                input={"gameplay": read("levels_cells.game.psy"), "streaming": True})["result"]
    rev = made["revision"]
    catalog = call("level.inspect", source=True)
    assert made["table"]["scenes"] == catalog["scenes"]
    scenes = {row["id"]: row for row in catalog["scenes"]}
    sample = {"from":[0,1,0],"to":[80,1,0]}
    row = project.mcp("level.inspect", id="shore", segment=sample)["scenes"][0]
    assert row == made["segment"]["scenes"][0]
    trace = row["segment"]
    assert trace["lookups"] == 3 and trace["metres"] == 80
    assert abs(trace["unownedMetres"] - 32) < 1e-9
    assert [s["owner"] for s in trace["intervals"]] == ["shore","ridge",None]
    assert trace["intervals"][2]["ground"] is None
    call("level.inspect", segment=sample, reject="choose id")
    call("level.inspect", id="shore", segment={"from":[0,1,0],"to":[0,1,0]}, reject="distinct")
    terrain = row["terrainWindow"]
    assert terrain["segments"] == 64 and terrain["spacing"] == .5
    assert terrain["owners"] == {"shore":[0,0],"ridge":[1,0]}
    assert terrain["sharedSamples"] == 65 and terrain["maxGap"] == 0
    assert terrain["heightBytes"] == 2*195*195 and terrain["triangles"] == 18*64*64
    assert terrain["clusters"] == 9*4*4 and terrain["vertices"] == 9*4*4*17*17
    assert scenes["shore"]["standins"]["sample"] == {"gate":"ridge"}
    assert scenes["ridge"]["standins"]["sample"] == {"pier":"shore"}
    assert scenes["kiln"]["standins"]["entities"] == 0
    assert all(s["entities"] == 3 and s["bodies"] == 1 for s in scenes.values())
    assert {e["id"] for e in call("level.members", id="shore")["rows"]} == {"hero","camera","pier"}
    items = [{"type":"region","bounds":[-100,-100,-100,100,100,100]},
             {"type":"nearest","origin":[18,2,-3.75],"maxDistance":2},
             {"type":"region","bounds":[90,90,90,100,100,100]}]
    region, hidden, outside = call("geometry.query", level="shore", items=items)["rows"]
    assert {hit["id"] for hit in region["hits"]} == {"hero","pier","camera"}
    assert hidden["hits"] == [] and outside["index"]["candidates"] == 0
    assert region["index"]["indexed"] == 3
    points = [[x/8, z/8] for x in range(94,175,2) for z in range(-32,33,4)]
    def samples(level, offset):
        shifted = [[x+offset,z] for x,z in points]
        return call("geometry.sample", level=level, items=[{"points":shifted}])["rows"][0]["samples"]
    heights = []
    for a,b in zip(samples("shore",0),samples("ridge",-32)):
        for key in ["height","normal","grade","path"]:
            assert a[key] == b[key], (key,a,b)
        heights.append(a["height"])
    assert max(heights)-min(heights) > .65
    bad = deepcopy(catalog["source"])
    bad["cells"]["terrain"]["segments"] = 96
    call("level.configure",base=rev,value=bad,dryRun=True,reject="segments")
    bad = deepcopy(catalog["source"])
    bad["scenes"]["ridge"]["terrain"]["elevation"] = .2
    call("level.configure",base=rev,value=bad,dryRun=True,reject="terrain seam")
    assert call("session.attach")["revision"] == rev
    patch = {"op":"set","entity":"gate","component":"Visual","field":"color","value":"#5093AA"}
    paint = call("scene.patch",base=rev,ops=[patch],requestKey="standin-paint")["revision"]
    for scene in call("level.inspect")["scenes"]:
        name = scene["id"]
        diff = {key for key,info in scene["dependencies"].items() if info != scenes[name]["dependencies"][key]}
        assert diff == ({"visual"} if name in ["shore","ridge"] else set()), (name,diff)
    rev = call("revision.revert",base=paint,revision=paint,requestKey="undo-paint")["revision"]
    return rev, scenes, dict(trace=trace, terrain=terrain, matchedSamples=len(heights),
                             minHeight=min(heights),maxHeight=max(heights), index=region["index"])


def exercise(project,browser):
    rev,scenes,report = author(project)
    run,_ = simulate(project,rev)
    out = Path(os.environ.get("CELLS_WINDOW_REPORT", project.temp/"proof"))
    out.mkdir(parents=True, exist_ok=True)
    if project.client:
        project.export(rev)
        report["ledger"] = project.compare(run)
        report["build"] = project.build
        report["camera"] = json.loads(project.node("levels_cells_window.mjs",project.base))
    if browser:
        report["player"] = json.loads(project.node("levels_cells_browser.mjs",project.dist,
            scenes["ridge"]["folder"],scenes["kiln"]["folder"],out,"window"))
    (out/"report.json").write_text(json.dumps(report,indent=2)+"\n")
    return report


if __name__ == "__main__":
    with fixture("cells-window") as (project,browser):
        print(json.dumps(exercise(project,browser),indent=2))
