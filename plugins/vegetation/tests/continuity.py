"""Reopen a committed stand and exercise contact and variation invariants."""
from collections import Counter
from copy import copy,deepcopy
import json
import tempfile
from pathlib import Path

from habitat import ROOT, Workshop, Population, digest, save
from authoring.population import grouped


def reject(fn, expected):
    try:
        fn()
    except ValueError as error:
        assert expected in str(error), str(error)
        return str(error)
    raise AssertionError("Expected rejection " + expected)


def durable(pop, plan, request):
    """Reattach without prior session caches, import, cook or terrain sampling."""
    workspace = pop.ws
    base = workspace.base
    folder = workspace.folder
    state, expected = pop.checkpoint(plan, request)
    file = folder / "checkpoint.json"
    save(file, state)
    data = json.loads(file.read_text())
    p = copy(workspace.client)
    p.session = None
    fresh = p.call("session.open", project=str(p.root), branch="main",
                   capabilities=["read","execute","stage","commit","acquire"], requestKey="reopen")
    assert fresh["session"] != workspace.client.session and fresh["revision"] == base
    p.session, p.base = fresh["session"], fresh["revision"]
    ws = Workshop(p, folder)
    tamper = deepcopy(data)
    tamper["plan"]["configuration"]["overrides"] = {}
    denial = reject(lambda:Population.reopen(ws,tamper,expected=expected), "checkpoint_digest")
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        wrong = Workshop(p,Path(tmp))
        missing = reject(lambda:Population.reopen(wrong,data,expected=expected), "checkpoint_missing_model")
        first = next(iter(data["models"]))
        save(wrong.folder/"models"/(first+".json"), {"name":first,"key":"untrusted"})
        invalid = reject(lambda:Population.reopen(wrong,data,expected=expected), "checkpoint_model")
        assert not wrong.cache and not wrong.surfaces
    reopened, prior = Population.reopen(ws, data, expected=expected)
    assert prior["index"] == plan["index"]
    assert reopened.commit(prior,request) == state["receipt"]
    same = reopened.preview(prior["configuration"],prior)
    assert same["work"]["mode"] == "road" and same["work"]["terrainSamples"] == 0
    assert not same["ops"] and same["index"] == plan["index"]
    assert p.call("session.attach")["revision"] == base
    assert ws.stats()["cacheHits"] == ws.stats()["totalCooks"] == 0
    assert len(ws.cache) == len(data["models"])
    save(folder/"reopen.json",dict(revision=base,sha256=expected,sessionChanged=True,
         assetsVerified=len(same["assetsVerified"]),models=len(ws.cache),cooks=len(ws.cooks),
         work=same["work"],unchanged=same["unchanged"],placements=digest(same["index"]),
         overrides=same["configuration"]["overrides"],refused=[denial,missing,invalid]))
    return reopened, prior


def continuity(ws):
    """Test the actual three ages of all four variants through the public grouper."""
    models = [m for m in ws.cache.values() if m["recipe"]["id"] == "valley-oak"]
    assert len(models) == 12 and len({m["specimen"] for m in models}) == 4
    cols = "id rejection layerIndex species age cell yawDeg leanDeg scale x y z".split()
    catalog = {m["name"]:m for m in models}
    def choose(order, age, skip=0):
        rows = [[f"watermill/0.0/0/canopy/{i}",None,0,"oak",age,"0.0",0,0,1,i,0,0]
                for i in range(skip,128)]
        groups, ids = grouped(dict(id="watermill", columns=cols, rows=rows,
                           layers=[dict(layer="canopy",collider=True)]), {"oak":order})
        return {k:v["model"] for k,v in ids.items()}
    counts = {}
    first = None
    for age in (.2,.5,1):
        selected = choose(models,age)
        assert selected == choose(list(reversed(models)),age)
        assert {k:v for k,v in list(selected.items())[7:]} == choose(models,age,7)
        family = {k:catalog[v]["specimen"] for k,v in selected.items()}
        assert len(set(family.values())) == 4
        assert {catalog[v]["age"] for v in selected.values()} == {age}
        if first is not None:
            assert first == family
        first = family
        counts[str(age)] = Counter(family.values())
    lib = "\n".join((ROOT/"runtime"/x).read_text() for x in ("fields.psy","contacts.psy"))
    contact = ws.run("""
const at=(x,dir)=>plantTracks.foot("boot",[x,0,0],{heading:dir,strength:1})
const left=plantTracks.link(null,[at(-1)])
const center=plantTracks.link(left.last,[at(0)])
const still=plantTracks.link(center.last,[at(0)])
const first=plantTracks.link(null,[at(0,[0,-1])])
const bend=(link,m,t)=>plantTracks.bend([[0,0],[80,80]],link.sources,m,t,36)
const landing=bend(first,null,1)
const arrived=bend(center,null,1)
const held=bend(still,arrived.memory,2)
const half=bend({sources:[]},held.memory,20)
const rest=bend({sources:[]},held.memory,38)
const van=plantTracks.wheels({wheel:({index})=>({found:true,tick:2,active:true,loaded:true,
   point:[index,0,.01]})},"van",12)
const fleet=plantTracks.link(null,van)
const limit=n=>plantTracks.bend([[11,0]],fleet.sources,null,2,36,n)
let refused=false
try{limit(17)}catch(e){refused=String(e).includes("vegetation.source_limit")}
return {arrived,held,landing,half,rest,baseline:limit(8),all:limit(12),refused}
""", {}, lib=lib)
    assert contact["arrived"]["rows"] == contact["held"]["rows"]
    assert [contact[k]["peak"] for k in ("arrived","held","half","rest")] == [1,1,.5,0]
    assert contact["landing"]["rows"][0]["bend"] == [0,-1]
    assert all(contact[k]["rows"][1]["bend"] == [0,0] for k in ("arrived","held","half","rest"))
    assert contact["baseline"]["clipped"] and contact["baseline"]["peak"] == 0
    assert not contact["all"]["clipped"] and contact["all"]["peak"] > .95 and contact["refused"]
    save(ws.folder/"continuity.json",dict(counts=counts,stable=digest(first),
         unchangedAfterReorder=True,unchangedAfterRemoval=True,contacts=contact))
