"""200 m continuity, competition, permissions and reversible plan test."""
from copy import deepcopy
import json
import argparse
from habitat import *
from authoring.population import BIOMES


def clearance(row):
    return row[14]>=4 and row[13]>=0 and row[11]<=35 and row[12]==0


def run(folder, export=False):
    road = dict(points=[[-100,-10],[-35,-2],[-10,0],[14,-2],[49,-3],[100,5]], width=3.8)
    cut = dict(points=[[-100,-10],[-35,-2],[-10,0],[0,13],[14,-2],[49,-3],[100,5]],width=3.8)
    cfg = dict(id="north-wood",seed=815,bounds=[-100,-100,100,100],cellM=50,
               biome="woodland",roads=[road],density=.122,propagation=dict(steps=1,chance=.44,radiusM=6),
               rules=dict(maxSlopeDeg=35,roadClearanceM=4),
               streams=[dict(points=[[31,-100],[31,100]],width=5)],
               exclusions=[dict(center=[-10,-19],radiusM=7.5)],
               region=dict(holes=[[[62,67],[62,83],[85,83],[85,67]]]),
               masks=[dict(kind="soil",bounds=[-68,-63,-49,-43],grid=[[.71,.18],[.01,.76]])])
    ws = init(folder,"edit",road)
    p = ws.client
    pop = assets(ws,cfg,moving=False)
    initial = pop.preview(cfg)
    save(folder/"initial.json", initial)
    print("Initial",initial["counts"],initial["reasons"],flush=True)
    assert not initial["conflicts"]
    reverse=pop.propose(dict(cfg,reverseCells=True))
    assert reverse["rows"] == initial["rows"]
    assert reverse["reasons"] == initial["reasons"]
    assert len({r[0] for r in initial["rows"]})==len(initial["rows"])
    accepted=[r for r in initial["rows"] if r[17] is None]
    assert all(clearance(r) for r in accepted)
    assert all((r[3]+10)**2+(r[5]+19)**2>=7.5**2 for r in accepted)
    assert all(not (62<r[3]<85 and 67<r[5]<83) for r in accepted)
    for reason in ["exclusion","road","shore","slope","soil","spacing"]:
        assert initial["reasons"][reason]>0
    open_sky = deepcopy(BIOMES)
    open_sky["layers"]["cover"]["minLight"] = .89
    demanding = pop.propose(dict(cfg, book=open_sky))
    rejected_light = {r[0]:r for r in demanding["rows"] if r[17]=="light"}
    comparison = next(r for r in accepted if r[0] in rejected_light and r[15]<.89)
    same_canopy = rejected_light[comparison[0]]
    assert comparison[18]==same_canopy[18] and comparison[15]==same_canopy[15]
    save(folder/"light.json",dict(fields=initial["columns"],shadeTolerant=comparison,
            lightDemanding=same_canopy, thresholds=[.16,.89]))
    assert initial["stats"]["preparedBytes"]==sum(v["bytes"] for v in initial["assetsVerified"].values())
    assert initial["stats"]["surfaces"]==3
    # A recipe can retain its model digest and still misdeclare a dependency.
    stale=deepcopy(next(x for x in pop.cooked.values() if any(source.get("id")
        for ref in x["refs"].values() for source in ref["inputs"])))
    bad=next(source for ref in stale["refs"].values() for source in ref["inputs"] if source.get("id"))
    bad["digest"]="0"*64
    try:
        ws.prepared(stale,revision=initial["base"])
        raise AssertionError("stale material accepted")
    except ValueError as exc:
        assert "vegetation.stale_asset "+bad["id"] in str(exc)
        material_refusal=str(exc)
    assert initial["base"]==p.call("session.attach")["revision"]
    before=pop.commit(initial,"plant-north")
    again=pop.commit(initial,"plant-north")
    assert again==before
    assert all(v["group"]+"--" in v["entity"] for v in initial["index"].values())
    same=pop.preview(cfg,initial)
    assert same["work"]["mode"]=="road" and same["work"]["examined"]==0
    assert not same["ops"] and not same["removed"] and same["unchanged"]==initial["accepted"]
    save(folder/"first-commit.json",before)
    exports=[]

    oak=next(r for r in accepted if r[2]=="valley-oak" and r[14]>8 and r[3]<-45 and abs(r[5])<88)
    erase=[r[0] for r in accepted if r[2]=="fern" and r[3]<-37][:2]
    overrides={oak[0]:dict(at=[round(oak[3]+.73,3),oak[5]],protect=True),
               **{k:dict(remove=True) for k in erase}}
    modified=dict(cfg,overrides=overrides)
    changes=pop.preview(modified,initial)
    assert not changes["conflicts"] and not changes["unmatched"]
    local={}
    def verify(name,config,previous,mode,plan=None):
        renewed=plan or pop.propose(config,previous)
        fresh=pop.propose(config)
        for key in ("rows","layers","counts","reasons","unmatched","conflicts","cache","binM"):
            if fresh[key]!=renewed[key]:
                pair=next(((a,b) for a,b in zip(fresh[key],renewed[key]) if a!=b),None) if isinstance(fresh[key],list) else None
                raise AssertionError((name,key,pair))
        work=renewed["work"]
        assert work["mode"]==mode and work["retained"]>0, (name,work)
        if mode=="sites":assert work["terrainSamples"]==work["scatter"]==0
        assert work["terrainSamples"]<len(renewed["rows"])*.05
        local[name]=dict(work=work,cold=fresh["work"],hash=digest(fresh["rows"]),
                         accepted=renewed["accepted"],reasons=renewed["reasons"])
        print(name,work["terrainSamples"],"terrain",work["examined"],"competition",work["retained"],"retained",flush=True)
        return renewed
    verify("pin",modified,initial,"overrides",changes)
    assert changes["work"]["terrainSamples"]>0
    # Include a seed parent moving well outside the original cell, clearing
    # both ends. Comparing every rejection also checks stale neighbour IDs.
    parent=next(r for r in accepted if r[0]+"s" in {q[0] for q in initial["rows"]})
    far=dict(cfg,overrides={parent[0]:dict(at=[53.1,-68.8],protect=True)})
    cross=verify("cross",far,initial,"overrides")
    assert cross["work"]["terrainSamples"]>=2
    verify("retire",dict(cfg,overrides={parent[0]:dict(remove=True)}),initial,"overrides")
    manual=pop.commit(changes,"pin-oak")
    from continuity import durable, reject
    pop,changes=durable(pop,changes,"pin-oak")
    ws=pop.ws
    p=ws.client
    verify("release",cfg,changes,"overrides")
    patches=[
       ("light",dict(masks=cfg["masks"]+[dict(kind="sunlight",bounds=[8,-90,72,-45],value=.02)])),
       ("soil",dict(masks=[dict(kind="soil",bounds=[-98,20,38,73],grid=[[0,.6],[1,.01]])])),
       ("density",dict(masks=[dict(kind="density",bounds=[-96,-88,-39,89],value=.32)])),
       ("water",dict(streams=[dict(points=[[31,-100],[-43,-17],[31,100]],width=6)])),
       ("clearing",dict(exclusions=cfg["exclusions"]+[dict(ring=[[-75,25],[-41,60],[-16,-8]])])),
       ("reserve",dict(region=dict(holes=[[[18,-18],[18,12],[57,12],[57,-18]]]))),
       ("mixed",dict(roads=[cut],rules=dict(maxSlopeDeg=33,roadClearanceM=4.3),
           masks=[dict(kind="soil",bounds=[25,5,71,81],value=.001)]))]
    for name,patch in patches:
        result=verify(name,dict(modified,**patch),changes,"sites")
        assert result["work"]["examined"]>0
    # A site edit and independent override can occur together.
    verify("mixedMove",dict(far,**patches[-1][1]),changes,"overrides")
    for name,rule in [("minimum",dict(minLight=.91)),("verge",dict(maxRoadM=14)),("bank",dict(maxShoreM=26))]:
        custom=dict(modified,rules={**cfg["rules"],**rule})
        warm=pop.propose(custom,changes)
        fresh=pop.propose(custom)
        assert warm["rows"]==fresh["rows"] and warm["reasons"]==fresh["reasons"]
        assert warm["accepted"]<changes["accepted"] and warm["work"]["terrainSamples"]==0
        local[name]=dict(work=warm["work"],cold=fresh["work"],hash=digest(fresh["rows"]),
                         accepted=warm["accepted"],reasons=warm["reasons"])
    assert ws.base==p.call("session.attach")["revision"]
    save(folder/"sites.json",local)
    save(folder/"overrides.json",changes)
    if export:
        exports.append(render(ws,"before"))
    assert len(erase)==2 and all(k not in changes["index"] for k in erase)
    reroute=dict(modified,roads=[cut])
    trail=[dict(op="geometry.layer",id="trail",input=dict(type="path",value=cut))]
    rerouted=pop.preview(reroute,changes,before=trail)
    cold=pop.propose(reroute)
    for key in ("rows","layers","counts","reasons","unmatched","conflicts","cache"):
        assert cold[key]==rerouted[key],key
    cost=rerouted["work"]
    assert cost["mode"]=="road" and cost["terrainSamples"]==0
    assert 0<cost["examined"]<len(cold["rows"])//2
    print("road work",cost,flush=True)
    # A different halo and propagated competition chain must also match
    # a fresh global solve, including every rejection and neighbour ID.
    for shape in ([],[dict(points=[[-100,-80],[100,70]],width=7)]):
        fresh=dict(modified,roads=shape)
        repeated=pop.propose(fresh,changes)
        assert repeated["work"]["mode"]=="road"
        assert repeated["rows"]==pop.propose(fresh)["rows"]
    assert not rerouted["conflicts"] and not rerouted["unmatched"]
    assert rerouted["index"][oak[0]]==changes["index"][oak[0]]
    assert all(k not in rerouted["index"] for k in erase)
    assert len(rerouted["affectedCells"])<16
    distant=[k for k,g in changes["groups"].items() if g["cell"] not in rerouted["affectedCells"]]
    assert distant
    def distant_hash(plan):return digest([plan["groups"][k] for k in distant])
    assert distant_hash(rerouted)==distant_hash(changes)
    assert rerouted["removed"] and rerouted["new"]
    save(folder/"reroute.json", rerouted)
    committed=pop.commit(rerouted,"reroute")
    assert pop.commit(rerouted,"reroute")==committed
    print("rerouted",rerouted["affectedCells"],len(rerouted["new"]),len(rerouted["removed"]),flush=True)
    if export:
        exports.append(render(ws,"after"))
        save(folder/"exports.json",exports)
    current_entities=p.call("scene.query",fields=["id"],limit=1)["total"]
    assert current_entities==rerouted["stats"]["entities"]["proposed"]
    old=p.call("revision.revert",base=ws.base,revision=ws.base,requestKey="undo-road")
    ws.base=old["revision"]
    restored=pop.preview(modified,changes)
    assert restored["work"]["mode"]=="full"
    assert restored["groups"]==changes["groups"] and restored["index"]==changes["index"]
    def entities(revision):
        rows=[]
        cursor=None
        while True:
            query=dict(fields=["id","components"],revision=revision,limit=128)
            if cursor:query["cursor"]=cursor
            page=p.call("scene.query",**query)
            rows+=page["rows"]
            cursor=page.get("cursor")
            if not cursor:break
        assert len(rows)==page["total"]
        return digest(rows)
    prior=entities(manual["revision"])
    assert prior==entities(ws.base)
    stale=pop.preview(reroute,restored,before=trail)
    brush=p.call("geometry.layer",base=ws.base,id="grade",requestKey="grade",
                 input=dict(type="brush",value=dict(center=[3,-5],radius=6,add=1)))
    try:
        pop.commit(stale,"obsolete")
        raise AssertionError("Stale plan accepted")
    except ValueError as e:
        assert "stale_preview" in str(e)
    ws.base=brush["revision"]
    snapshot=json.loads((folder/"checkpoint.json").read_text())
    reject(lambda:Population.reopen(Workshop(p,folder),snapshot,expected=digest(snapshot)),
           "checkpoint_revision")
    errors=[]
    for bad in [dict(cfg,density=1000),dict(cfg,biome=[dict(layer="cover",species={"missing":1})])]:
        try:
            pop.preview(bad)
            raise AssertionError("Invalid recipe accepted")
        except (ValueError,RuntimeError) as e:
            err=str(e)
            expected="missing_asset" if "missing" in str(bad["biome"]) else "budget"
            assert expected in err,err
            errors.append(err[err.index("vegetation."):][:150])
    assert ws.base==p.call("session.attach")["revision"]
    report=dict(material_refusal=material_refusal,local=cost,cold=cold["work"],before=before,manual=manual,after=committed,undoRevision=old["revision"],
                staleRejectedAt=ws.base,stationaryGroupCount=len(distant),distantHash=distant_hash(changes),
                restoredSceneHash=prior,overrides=overrides,accepted=initial["accepted"],counts=initial["counts"],
                rejected=initial["reasons"],cellOrderInvariant=True,affectedCells=rerouted["affectedCells"],
                rejectedExamples=errors,haloM=rerouted["haloM"],records=initial["stats"],
                explanation=explain(rerouted,oak[0]),nearest=explain(rerouted,[0,10]))
    save(folder/"result.json",report)
    print("verified",prior,flush=True)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    ap.add_argument("--export",action="store_true")
    args=ap.parse_args()
    run(args.out.resolve(),args.export)
