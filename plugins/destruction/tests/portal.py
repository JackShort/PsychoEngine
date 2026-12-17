"""An asymmetric rotating doorway, independently prepared by two public paths."""
import argparse
import math
from game import *
from publish import publish
from bind import rotate
from solid import plus,sub
from asteroid import moment,errors
sys.path.insert(0,str(ROOT/"cook"))
from comparison import run as cook

def source():
    def part(name,centre,size,density):
        return dict(id=name,centre=centre,size=size,properties=dict(density=density))
    return dict(id="portal",version=1,material="wood",collision="compound",
        free=True,anchors=[],velocity=[.12,-.02,.07],spin=[0,.28,.11],
        pieces=[part("left",[-1.1,1,0],[.34,2,.5],1100),
                part("right",[1.1,1,0],[.34,2,.5],520),
                part("top",[0,2.18,0],[2.54,.36,.5],650)])


GAME="""
function step(f){
 const d=f.extension("destruction"),{target,revision}=collection,actors={}
 const stage=destructionStep(f,collection,actors,d),s=f.state
 if(f.tick===32||f.tick===44)d.methods.detach("left",{target,revision,request:1,group:1,cause:55})
 if(f.tick===61)d.methods.detach("right",{target,revision,request:2,group:2,cause:56})
 if(f.results.left)s.left=f.results.left
 if(f.results.right)s.right=f.results.right
 const info=d.methods.inspect({target})
 s.events=s.events||[]
 while(s.events.length<info.sequence&&s.events.length<48)
   s.events.push(d.methods.event({target,sequence:s.events.length+1}))
 if(stage.changing)s.change={tick:f.tick,activated:stage.activated,retired:stage.retired}
 return {actors}
}
return {step}
"""


def build(p,mode):
    spec=source()
    physics=dict(gravityScale=0.,terrain=False,angularDamping=0.,linearDamping=0.,canSleep=False)
    spec.update(body=physics,motion="query")
    reference=cook("compile",source=spec)
    files=reference["files"]
    if mode=="cooked":
        sys.path.insert(0,str(TOOLS/"cookguest"))
        import verify
        with gb.sandbox() as author:
            assemble.install(author,["destruction"])
            sha=verify.release(author,"destruction")
            output=verify.cook(author,"destruction",sha,"compile",dict(source=spec),"portal")
            assert verify.hashes(output)==reference["hashes"]
            files={k:verify.artifact(author,output,k) for k in output["files"]}
            assert verify.close(files,reference["files"])
            proof=author.call("plugin.run",id="destruction",case=files["probe"])["report"]
            assert proof["tick"]==1 and proof["methods"][0]["result"]["available"]
    asset,_=prepare(files["recipe"])
    if mode=="cooked":
        b=files["binding"]
        assert b["controller"]["motion"]=="query"
        for entry in b["actors"].values():
            assert all(entry["body"][k]==v for k,v in physics.items())
    else:
        b=binding(asset,shape_call=p.call,body=physics,motion="query",
                  collision=mode,free=True,velocity=spec["velocity"],spin=spec["spin"])
    assert b["controller"]["groups"]==dict(left=1,right=2,top=4)
    body=b["actors"]["portal.piece7"]["body"]
    key="portal.piece7"
    if mode!="bounds":
        assert body["shape"]["type"]=="compound"
        shape=body["shape"]
        fit=p.call("geometry.compound",items=[dict(shape=shape,mass=body["mass"])])["rows"][0]
        assert len(fit["parts"])==3 and abs(fit["volume"]-1.1372)<1e-6
        assert .25<math.dist(fit["centroid"],body["centerOfMass"])<.4
        assert math.dist(b["publication"][key]["centre"],[-.25580792,1.41353853,0.])<1e-6
    visuals={} if mode=="cooked" else publish(p,asset,b["publication"])["visuals"]
    opts=dict(eye=[1.35,1.57,4.98],focus=[0,1.21,0],fov=35,
              play=dict(sdk=dict(version=1,actorView="none",preserveF32=True)))
    rev=world(p,b,GAME,visuals=visuals,options=opts)
    return b,rev


def probes(p,run,b,owner,state,blocked):
    q=state["rotation"]
    pivot=b["publication"][owner]["pivot"]
    def point(x,y):
        return plus(state["translation"],rotate(q,sub([x,y,2],pivot)))
    direction=rotate(q,[0,0,-1])
    queries={k:dict(type="ray",origin=point(x,y),direction=direction,distance=4)
             for k,x,y in [("centre",0,1),("left",-1.1,1),("right",1.1,1),("beam",0,2.18)]}
    queries["walker"]=dict(type="sweep",translation=point(0,1),
        shape=dict(type="capsule",radius=.21,halfHeight=.59),displacement=rotate(q,[0,0,-4]))
    readings={}
    for key,query in queries.items():
        query["filter"]=dict(terrain=False)
        hits=p.call("physics.query",run=run,query=query)["hits"]
        solid=blocked or key not in ("walker","centre")
        assert [h["id"] for h in hits]==([owner] if solid else []),(key,query,hits)
        if hits and query["type"]=="ray":
            assert abs(hits[0]["distance"]-1.75)<.0001
        readings[key]=dict(query=query,hits=hits)
    return readings


def trial(p,folder,mode):
    b,rev=build(p,mode)
    run=start(p,rev,folder)
    t=0
    rows=[]
    for end in [1,24,31,32,33,34,45,60,61,62,63,79,110]:
        snap=step(p,run,t,end)
        t=end
        obs=bodies(p,run)
        owners=verify_owners(b,obs)
        poses=p.call("play.actors",run=run,limit=128,fields=["inertiaOrientation"])
        for row in poses["rows"]:
            if row["id"] in owners:
                obs[row["id"]]["inertiaOrientation"]=row.get("inertiaOrientation",[0,0,0,1])
        assert len(owners)==(1 if t<33 else 2 if t<62 else 3)
        snap["owners"]=owners
        snap["motion"]={key:obs[key] for key in owners}
        snap["momenta"]=moment(obs,owners)
        if t in (1,24,32):
            snap["sensors"]=probes(p,run,b,owners[0],obs[owners[0]],mode=="bounds")
        if t==32:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="spinning")["snapshot"]
        rows.append(snap)
        if mode=="bounds" and t==32:
            stop(p,run,t)
            return rows
    samples={r["tick"]:r["momenta"] for r in rows}
    changes=[errors(samples[t],samples[t+1]) for t in (32,61)]
    assert all(max(e.values())<=.001 for e in changes),changes
    events=rows[-1]["state"]["events"]
    assert [e["tick"] for e in events if e["kind"]==1]==[33,62]
    assert len(events)==len({e["id"] for e in events})
    p.call("run.restore",run=run,expectedTick=t,snapshot=save,requestKey="rewind")
    t=32
    restored=[]
    for prior in rows:
        at=prior["tick"]
        if at<=32:continue
        assert step(p,run,t,at,key="again")["digest"]==prior["digest"]
        restored.append(at)
        t=at
    stop(p,run,t)
    if folder:
        rays={str(s["tick"]):s["sensors"] for s in rows if "sensors" in s}
        route(p,folder,rev,rows,dict(ids=list(b["actors"]),captures=[1,24,32,33,62,110],
                                    rays=rays))
        gb.write(folder/"compound.json",dict(changes=changes,restored=restored,
                 release=b["source"],colliders=b["publication"]))
    print(mode,changes,len(restored),"restores",flush=True)
    return rows


def exercise(out):
    results={}
    for mode in ("bounds","compound","cooked"):
        with gb.sandbox() as p:
            results[mode]=trial(p,out if mode=="cooked" else None,mode)
    for i in range(4):
        a,b=[results[k][i] for k in ("compound","cooked")]
        for field in ("rotation","translation","worldCenterOfMass","velocity","angularVelocity"):
            assert math.dist(a["motion"]["portal.piece7"][field],
                             b["motion"]["portal.piece7"][field])<1e-5
    if out:gb.write(out/"controls.json",results)


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    exercise(args.parse_args().out)
