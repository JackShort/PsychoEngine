"""Exercise the public district library in a fresh project. No live data is touched."""
from copy import deepcopy
from pathlib import Path
from xml.etree import ElementTree
import json
import math
import os
import sys

from engine_fixture import fixture, ROOT
sys.path.insert(0, str(ROOT / "scripts"))
from author import with_libraries

SOURCE = with_libraries(ROOT / "tests/fixtures/district.psy")
RECIPE = json.loads((ROOT / "tests/fixtures/district.json").read_text())
NAME = RECIPE["id"]


def setup(project):
    c = project.call
    rev = c("session.attach")["revision"]
    ground = dict(form="flat",turf="#63724B",trail="#917555",water="dry",
        field=dict(origin=[-5,-16],spacing=1,columns=11,rows=2,cm=([0,0,-24,-98,-188,-198,-181,-97,-24,0,0]*2)),
        hydrology=dict(bodies=[dict(id="brook",kind="river",points=[[0,-.37,-90],[0,-.42,90]],width=6.2,speed=.8,flow=[0,0])]))
    hill=dict(type="brush",value=dict(center=[-10,-6],radius=8.4,add=.23))
    ops=[dict(op="terrain.configure",value=ground),dict(op="geometry.layer",id="rise",input=hill)]
    rev = c("scene.patch",base=rev,ops=ops,requestKey="create")["revision"]

    # Deliberately off-center input models must fit sockets and terrain in world space.
    def prepare(name,parts):
        nonlocal rev
        output=c("models.prepare",base=rev,id=name,geometry={"kind":"group","parts":parts},
                 author="District tests",license="Original engine test data",distribute=True,requestKey="cook-"+name)
        rev=output["revision"]
        return output["details"]["digest"]

    def primitive(kind,x,y,z,dx,dy,dz,hex):
        return dict(kind=kind,translation=[x,y,z],size=[dx,dy,dz],segments=8,color=hex)
    pine=prepare("fir",[
        primitive("cylinder",5,2.5,-2,.3,3,.3,"#5D392A"),
        primitive("cone",5,4,-2,2.35,2.5,2.35,"#315B44"),
        primitive("cone",5,5,-2,1.9,2.3,1.9,"#295C43"),
        primitive("cone",5,6,-2,1.21,2.0,1.21,"#386A4E")])
    post=prepare("column",[
        primitive("box",.5,1,0,.6,2,.6,"#795C46"),
        primitive("box",.5,1.1,0,.57,1.95,.57,"#BC8D50"),
        primitive("box",.5,.12,0,.83,.24,.83,"#564942"),
        primitive("box",.5,1.98,0,.83,.18,.83,"#564942")])

    # Reuse the engine team’s local color tile and its original grant as a surface.
    frame = ROOT/"tests/fixtures/folio.ui/frame.png"
    path = project.root/"assets"/frame.name
    path.parent.mkdir(exist_ok=True)
    path.write_bytes(frame.read_bytes())
    inserted = c("asset.import", base=rev,id="glaze", path=str(path),
        settings={"kind":"surface"}, author="Engine fixtures", license="Original engine test data",
        distribute=True, requestKey="glaze")
    rev=inserted["revision"]
    glaze=c("asset.list",search="glaze")["rows"][0]["digest"]
    return rev, hill, {"fir": pine, "column": post, "glaze": glaze}


def district(project, key, reject=None, **values):
    if "recipe" not in values:
        values["id"] = NAME
    message = project.call("script.run", source=SOURCE, requestKey=key, input=values, reject=reject)
    if reject is None:
        assert not message["truncated"] and message["calls"] < 128
        return message["result"]


def polygon(bounds):
    left, near, right, far = bounds
    return {"outer":[[left,near], [right,near], [right,far], [left,far]]}


def check_svg(diagram):
    svg = ElementTree.fromstring(diagram)
    assert svg.tag == "{http://www.w3.org/2000/svg}svg"
    assert {"houses","streets","bridges","kept","walls","canopy"} <= {g.get("id") for g in svg}
    assert all(e.tag.split("}")[-1] in ("svg","g","path","ellipse","circle") for e in svg.iter())


def one_object(project, revision, entity):
    row = project.call("scene.query",revision=revision,search=entity,limit=32)["rows"]
    return next((v["components"] for v in row if v["id"] == entity), None)


def plan(project, rev, assets, out):
    c = project.call
    base = dict(recipe=RECIPE,base=rev,map=True)
    a = district(project, "plan", **base)
    assert not a["committed"] and a["changes"] > 0 and a["revision"] == rev
    assert not a["warnings"], a["warnings"]
    assert {item["id"]:item["digest"] for item in a["assets"]} == assets
    check_svg(a["svg"])
    out.mkdir(exist_ok=True,parents=True)
    (out/"map.svg").write_text(a["svg"])
    assert c("session.attach")["revision"] == rev and c("scene.query")["total"] == 1

    winter = deepcopy(RECIPE)
    winter["season"] = "winter"
    for biome in winter["biomes"]:
        biome["years"] = 20
    later = district(project, "winter", recipe=winter, map=True)
    assert later["tree"] != a["tree"] and later["houses"] == a["houses"]
    check_svg(later["svg"])
    assert later["svg"] != a["svg"]
    (out/"winter.svg").write_text(later["svg"])
    now = {t["entity"]:t for t in a["trees"]}
    taller = 0
    for t in later["trees"]:
        if t["entity"] in now:
            current = now[t["entity"]]
            assert t["at"] == current["at"] and t["age"] == current["age"]+20
            assert t["height"] >= current["height"]
            taller += t["height"] > current["height"]
            if t["species"] == "oak":
                assert t["leaves"] is None and current["leaves"] == "#CC6929"
    assert taller >= 4
    alternate = district(project,"alternate",recipe=dict(RECIPE,seed=101))
    assert alternate["tree"] != a["tree"] and alternate["trees"] != a["trees"]
    assert alternate["roads"] == a["roads"]

    district(project,"stale",mode="apply",recipe=winter,expectedTree=a["tree"],reject="reviewed plan")
    district(project,"bad-asset",mode="apply",recipe=dict(RECIPE,models={"wall":"absent"}),reject="unknown asset")
    district(project,"keep",mode="apply",recipe=dict(RECIPE,keep=[[-7,-1,-6,1]]),reject="protected area")
    blocked = deepcopy(RECIPE)
    blocked["walls"][0]["gates"][0]["width"] = 1.5
    district(project,"gate",mode="apply",recipe=blocked,reject="closes a road")
    wet = deepcopy(RECIPE)
    wet["roads"][0]["bridges"][0]["range"][1] = .73
    district(project,"wet",mode="apply",recipe=wet,reject="dry abutments")
    assert c("session.attach")["revision"] == rev

    stage = district(project,"stage",mode="stage",expectedTree=a["tree"],**base)
    assert stage["tree"] == a["tree"] and not stage["committed"]
    assert c("session.attach")["revision"] == rev
    save = c("tx.commit",base=rev,stageId=stage["stageId"],requestKey="publish")
    rev = save["revision"]
    assert save["tree"] == a["tree"]
    repeated = district(project,"repeat",mode="apply",base=rev,map=True)
    assert repeated["tree"] == a["tree"] and repeated["changes"] == 0
    assert repeated["revision"] == rev and not repeated["committed"]
    assert repeated["svg"] == a["svg"]
    info = district(project,"source",mode="inspect")["source"]
    assert info["recipe"] == RECIPE and info["outputs"] == a["outputs"]
    assert dict(info["assets"]) == assets
    assert c("project.validate")["verdict"] == "pass"
    return rev, repeated


def check_site(project, rev, site, assets):
    c = project.call
    assert len(site["lots"]) == 6 and len(site["houses"]) == 5
    assert any(v.get("reason")=="noRectangle" for v in site["rejected"])
    lots = {v["id"]:v for v in site["lots"]}
    fit = [dict(op="subtract",regions=[h["footprint"]],other=lots[h["lot"]]["regions"])
           for h in site["houses"]]
    assert all(v["area"] < .0001 for v in c("geometry.polygon",items=fit)["rows"])
    assert len({h["storeys"] for h in site["houses"]}) == 2
    assert all(h["door"]["grade"] < .32 and h["door"]["height"] > 2 for h in site["houses"])
    assert site["walls"][0]["gates"][0]["headroom"] >= 3
    gate = one_object(project,rev,site["walls"][0]["entity"])
    assert sum(p.get("asset") == "column" for p in gate["Visual"]["parts"]) == 2
    facade = one_object(project,rev,site["houses"][0]["entity"])
    assert any(p.get("material") == "glaze" for p in facade["Visual"]["parts"])

    trees = site["trees"]
    spacing = {b["id"]:b["spacing"] for b in site["biomes"]}
    assert len(trees) >= 20 and {t["species"] for t in trees} == {"oak","pine","cypress"}
    assert any(v.get("reason")=="crownSpacing" for v in site["rejected"])
    obstruction = [r["lane"] for r in site["roads"]]
    obstruction.extend(h["footprint"] for h in site["houses"])
    obstruction.extend(polygon(b) for b in RECIPE["keep"]+RECIPE["blocked"])
    checks = []
    for i,t in enumerate(trees):
        x,y,z = t["at"]
        for other in trees[:i]:
            u,_,v=other["at"]
            distance = math.hypot(x-u,z-v)
            assert distance >= max(t["radius"]+other["radius"], spacing[t["biome"]], spacing[other["biome"]])-.001
        if t["biome"] == "hedge":
            assert z+t["radius"] < -11
        disk = {"outer":[[x+t["radius"]*math.cos(i*math.pi/8),z+t["radius"]*math.sin(i*math.pi/8)]
                         for i in range(16)]}
        checks.append(dict(op="intersect",regions=[disk],other=obstruction))
    assert all(v["area"] < .0001 for v in c("geometry.polygon",items=checks)["rows"])

    firs = [t for t in trees if t["asset"] == "fir"]
    assert len(firs) >= 2
    fits = c("geometry.collision",items=[dict(entity=t["entity"],settings={"kind":"box"}) for t in firs])
    for row,t in zip(fits["rows"],firs):
        assert row["source"]["assets"][0]["digest"] == assets["fir"]
        low, high = row["bounds"]["min"], row["bounds"]["max"]
        assert abs(low[1]-t["at"][1]) < .0001
        assert abs(high[1]-low[1]-t["height"]) < .0001
        for i in (0,2):
            assert abs((low[i]+high[i])/2-t["at"][i]) < .0001


def check_road(project, site):
    c = project.call
    r = site["roads"][0]
    bridge = site["bridges"][0]
    pieces = [project.mcp("geometry.inspect",id=p["entity"],source=True)["recipe"]["mesh"]
              for p in r["pieces"]]
    assert len(pieces)==3 and bridge["freeboard"] >= .36 and bridge["piers"] >= 4
    for a,b in zip(pieces,pieces[1:]):
        for prop in ["positions","uv"]:
            assert a[prop][-3:] == b[prop][:3]
    for road in site["roads"]:
        assert road["grade"] < .28 and road["crossGrade"] < .22 and road["minLift"] > 0
    deck = pieces[1]
    assert all(deck["uv"][i][1] < deck["uv"][i+3][1] for i in range(len(deck["uv"])-3))
    station = min(deck["positions"][1::3],key=lambda v:abs(v[0]))
    sample = c("geometry.sample",items=[{"points":[[station[0],station[2]]]}])["rows"][0]["samples"][0]
    assert sample["waterDepth"] > 1
    assert station[1]-sample["waterLevel"] >= bridge["freeboard"]
    down = dict(type="ray",origin=[station[0],2,0],direction=[0,-1,0],distance=6)
    side = dict(type="sweep",shape={"type":"sphere","radius":.12},
                translation=[station[0],station[1]+.54,0],displacement=[0,0,3])
    a,b = c("geometry.query",items=[down,side])["rows"]
    assert a["hits"][0]["id"] == bridge["deck"] and a["hits"][1]["id"] == "@terrain"
    assert abs(a["hits"][0]["point"][1]-station[1]) < .0001
    assert b["hits"][0]["id"] == bridge["rail"] and 1 < b["hits"][0]["distance"] < 1.9
    return pieces[0]


def edits(project, rev, hill, site, road):
    c = project.call
    distant = c("terrain.sample",points=[[21,-19]])["samples"]
    first,second = (t["entity"] for t in site["trees"][:2])
    layer = site["roads"][0]["layer"]
    hill["value"]["add"] = .29
    stamp = dict(type="path",value=dict(points=[[-21,0],[9.5,0]],width=2.85))
    ops = [dict(op="set",entity=first,component="Transform",field="translation",value=[-20.,0.,-18.]),
           dict(op="remove",entity=second),
           dict(op="geometry.layer",id=layer,action="override",input=stamp),
           dict(op="geometry.layer",id="rise",input=hill)]
    rev = c("scene.patch",base=rev,ops=ops,requestKey="edit")["revision"]
    next_site = district(project,"grade",base=rev,mode="apply")
    assert next_site["committed"] and next_site["overrides"] == [first] and next_site["suppressed"] == [second]
    assert next_site["trees"][0]["preserved"] and next_site["trees"][0]["at"] == [-20,0,-18]
    assert next_site["trees"][1]["suppressed"] and not next_site["orphans"]
    assert {"id":layer,"reason":"manualLayer"} in next_site["warnings"]
    assert c("geometry.layers")["rows"][1]["overridden"]
    assert c("terrain.sample",points=[[21,-19]])["samples"] == distant
    changed_road = check_road(project,next_site)
    assert changed_road["positions"] != road["positions"] and changed_road["uv"] == road["uv"]
    assert next_site["houses"][0]["center"][1] > site["houses"][0]["center"][1]
    assert district(project,"grade-again",mode="apply")["changes"] == 0

    trimmed = deepcopy(RECIPE)
    trimmed["biomes"] = trimmed["biomes"][1:]
    remove = district(project,"clear-west",recipe=trimmed,mode="apply")
    assert {o["entity"] for o in remove["orphans"]} == {first,second}
    assert all(o["suggested"] and o["suggested"]["distance"] > 0 for o in remove["orphans"])
    assert len(remove["stale"]) > 6
    assert district(project,"trim-again",mode="apply")["changes"] == 0
    restored = district(project,"regrow",recipe=RECIPE,mode="apply")
    assert not restored["orphans"] and restored["suppressed"] == [second]
    assert one_object(project,restored["revision"],first)["Transform"]["translation"] == [-20,0,-18]
    assert one_object(project,restored["revision"],second) is None
    assert district(project,"regrow-again",mode="apply")["changes"] == 0
    return restored


def survey(project, rev, site):
    """Each proof starts outside the gate. The controller must pass the complete route."""
    c = project.call
    actor = dict(op="create",id="courier",at=[-20.125,.977,-.125],
                 components={"Driver":{},"Body":{"kind":"kinematic","shape":{
                     "type":"capsule","radius":.3,"halfHeight":.6}}})
    nav = dict(bounds=[-22,-11,18,11],cell=.25,profiles={"walk":{"radius":.3,"height":1.8}})
    test = c("scene.patch",base=rev,ops=[actor,dict(op="navigation.configure",value=nav)],
             requestKey="walk")["revision"]

    def reach(point):
        proof = c("navigation.prove",actor="courier",goal={"to":point,"speed":4},ticks=760,stride=20)
        assert proof["controllerVerified"] and proof["arrived"],(point,proof["agent"],proof["trace"][-1])
        assert proof["maxPenetration"] < .004
        return proof

    cross = reach([14.875,.077,-.125])
    assert cross["unsupportedTicks"] == 0
    expected = {p["entity"] for r in site["roads"][:2] for p in r["pieces"]}
    expected.add(site["junctions"][0]["entity"])
    assert set(cross["supports"]) == expected
    for house in site["houses"]:
        proof = reach(house["door"]["inside"])
        assert proof["trace"][-1]["support"] == house["entity"], proof["trace"][-1]
    undo = c("revision.revert",base=test,revision=test,requestKey="walk-remove")
    result = dict(distance=cross["distance"],ticks=cross["duration"],supports=len(cross["supports"]),
                  usableDoors=len(site["houses"]))
    return undo["revision"], result


def exercise(project, graphical):
    c = project.call
    out = Path(os.environ.get("DISTRICT_REPORT",project.temp/"evidence"))
    rev,hill,assets = setup(project)
    rev,site = plan(project,rev,assets,out)
    check_site(project,rev,site,assets)
    road = check_road(project,site)
    rev,proof = survey(project,rev,site)
    grown = edits(project,rev,hill,site,road)
    rev = grown["revision"]
    camera=[dict(op="set",entity="camera",component="Transform",field="translation",value=[13.2,21.8,24]),
            dict(op="set",entity="camera",component="Camera",field="target",value=[-1,.15,-1.2]),
            dict(op="set",entity="camera",component="Camera",field="fov",value=46),
            dict(op="game.set",field="environment.sun",value=[.32,.68,.67]),
            dict(op="game.set",field="environment.clouds",value=.25)]
    rev=c("scene.patch",base=rev,ops=camera,requestKey="frame")["revision"]
    assert c("project.validate")["verdict"] == "pass"
    report = dict(tree=site["tree"],cost=site["cost"],trees=len(site["trees"]),
                  lots=len(site["lots"]),roads=len(site["roads"]),bridge=site["bridges"][0],
                  geometry=True,variations=True,preservedEdits=True,walk=proof)
    if project.client:
        project.export(rev)
        report["export"] = project.build
    if graphical:
        report["browser"] = json.loads(project.node("district_browser.mjs",project.dist,out))
    (out/"report.json").write_text(json.dumps(report,indent=2)+"\n")
    return report


if __name__ == "__main__":
    with fixture("district") as (game,browser):
        print(json.dumps(exercise(game,browser),indent=2))
