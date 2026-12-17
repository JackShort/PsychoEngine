"""Build Lantern Hill from a blank project and audit the exact exported revisions."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import json
import shutil
import subprocess
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"examples"))
from epoch import ROOT, Project, Workshop, assets, assemble, install, review, write, FIELDS, STAGES

ACTIONS=[(5,"age"),(29,"age"),(52,"season"),(61,"season"),(70,"season"),(79,"season"),
         (87,"view"),(90,"view"),(96,"wind"),(124,"wind"),(150,"wind"),(192,"foot")]
TICKS=[3,14,15,22,38,39,46,54,63,72,80,89,99,117,138,165,248,385]

def safeguards(p,batch):
    checks=Workshop(p,p.temp).run("""
const p=ctx.input
const changed=[],updates={},f={tick:3,change:(id,v)=>changed.push([id,v.enabled])}
const state={stable:p.stable,normalizedAge:.44,season:1,tick:2}
const deferred=plantStages.sync(f,updates,p,null,{...state,occupied:true})
const on=plantStages.sync(f,updates,p,deferred,state)
const off=plantStages.sync(f,updates,p,on,{...state,removed:true})
const retry=plantStages.sync(f,updates,p,off,state)
function rejects(a){
 try {plantStages.select(p,a)}catch(e){return String(e)}
 throw Error("invalid sample")
}
const contact=(x,grounded=true)=>plantTracks.foot("boot",[x,0,0],{grounded})
const a=plantTracks.link(null,[contact(-1)])
const b=plantTracks.link(a.last,[contact(1)])
const skip=plantTracks.link(a.last,[contact(5)])
const air=plantTracks.link(a.last,[contact(-.2,false)])
const next=plantTracks.link(air.last,[contact(1)])
const unloaded=plantTracks.wheels({wheel:()=>({point:[0,0,0],tick:2,found:true,active:true,loaded:false})},"van",1)
const probe=source=>plantTracks.bend([[0,0]],source.sources,null,4)
const hit=probe(b)
return {deferred,on,off,retry,changed,visible:Object.keys(updates).filter(k=>updates[k].visible),
 invalid:[rejects({...state,stable:54}),rejects({...state,normalizedAge:-.1})],
 peak:hit.peak,miss:[probe(skip).peak,probe(next).peak,probe(air).peak,
   probe(plantTracks.link(null,unloaded)).peak,plantTracks.bend([[0,0]],[],hit.memory,40).peak],
 overflow:probe({sources:Array.from({length:9},()=>b.sources[0])}).clipped}
""",batch["stage"]["plan"],lib=FIELDS+"\n"+STAGES+"\n"+(ROOT/"runtime/contacts.psy").read_text())
    assert checks["deferred"]["deferred"] and checks["deferred"]["slot"]==0
    assert checks["on"]["slot"]==1 and checks["off"]["slot"]==checks["retry"]["slot"]==-1
    assert checks["changed"]==[["oak-0-solid-0",False],["oak-1-solid-0",True],["oak-1-solid-0",False]]
    assert not checks["visible"] and checks["overflow"]
    assert "identity" in checks["invalid"][0] and "age" in checks["invalid"][1]
    assert checks["peak"]>.7 and not any(checks["miss"])
    return checks

def interface(p,live):
    actions=["age","season","view","wind","foot"]+(["wheel"] if live else [])
    results=[]
    for size in ([390,742],[1120,630]):
        args=dict(viewport=dict(size=size),model=dict(phase="playing",state=dict(live=live)),
                  inputs=[dict(type="activate",node=k) for k in actions])
        r=p.call("ui.test",**args)
        assert r==p.call("ui.test",**args)
        rows=[x for x in r["ui"]["rows"] if x.get("id") in actions]
        assert len(rows)==len(actions) and all(x.get("hitPoint") for x in rows)
        assert [x["name"] for x in r["commands"]]==actions
        assert not r["draw"]["dropCount"]
        results.append(dict(size=size,buttons=rows,commands=r["commands"],digest=r["ui"]["digest"]))
    return results

def verify(rows,live):
    states={r['tick']:r['state'] for r in rows}
    for tick,s in states.items():
        stage=s["display"]
        assert s["errors"]==0 and not s["clipped"] and s["distant"]==[0,0],(tick,s)
        assert s["rays"]==tick and stage["sourceTick"]==tick-1
        assert stage["stable"]==3107 and s["guest"]==live
        assert stage["slot"]==int(tick>=14)+int(tick>=38)==stage["count"]
        assert stage["changed"]==([0,14,38][stage["slot"]])
        if live:
            w=s["met"]
            assert w["flag"]==w["wind"]==w["requested"] and not w["clipped"]
            assert w["source"]==w["flagSource"]==tick-2 and w["tick"]==w["received"]==tick-1
            assert w["ready"] and s["vehicle"]["contacts"]==4
            assert all(w["contact"] and w["tick"]==tick-1 for w in s["vehicle"]["wheels"])
    assert [states[t]["clock"] for t in [3,22,46]]==[98,210,322]
    assert [states[t]["phase"] for t in [46,54,63,72,80]]==["Spring","Summer","Autumn","Winter","Spring"]
    assert states[46]["display"]["parts"]==states[80]["display"]["parts"]
    assert len(states[46]["display"]["parts"])==3 and len(states[54]["display"]["parts"])==2
    assert states[72]["display"]["parts"]==["oak-2-wood"]
    assert states[99]["breeze"]>states[138]["breeze"]>states[165]["breeze"]==0
    assert states[248]["grounded"] and states[248]["peak"]>.2 and states[385]["peak"]==0
    if live:
        for tick,day in [(54,177),(63,283),(72,12),(80,114)]:
            eco=states[tick]["ecology"]
            assert eco["tick"]==tick-1 and eco["day"]==day
            assert (eco["cover"]>.01)==(tick!=72)
            assert (eco["flowering"]>.01)==(tick==80)
        assert states[538]["peak"]>.2 and states[575]["peak"]>.2 and states[640]["peak"]==0
        assert states[99]["met"]["pascals"]>1
        assert states[117]["met"]["orientation"][2]-states[89]["met"]["orientation"][2]>.36
        assert states[117]["signal"][2]>8 and states[138]["signal"][2]<-5
    return states

def route(p,folder,build):
    name=folder.name
    live=name=="live"
    ticks=TICKS+([538,575,640] if live else [])
    actions=ACTIONS+([(441,"wheel")] if live else [])
    run=p.call("run.start",revision=build["revision"],seat=0,requestKey=name+"/start")["run"]
    for tick,key in actions:
        for offset,value in [(0,{key:1}),(1,{})]:
            t=tick+offset
            p.call("run.input",run=run,expectedTick=0,
                   command=dict(action="input",id="key"+str(t),tick=t,input=value),requestKey=run+"/key"+str(t))
    rows=[]
    old=0
    for t in ticks:
        r=p.call("run.step",run=run,ticks=t-old,expectedTick=old,requestKey=run+"/step"+str(t))
        if r.get("tick")!=t:
            raise RuntimeError(r.get("failure",r))
        state=p.call("play.inspect",run=run)["state"]
        rows.append(dict(tick=t,state=state,digest=r["digest"]))
        print(name,t,state["clock"],state["phase"],state["observed"],round(state["peak"],3),flush=True)
        old=t
    take=dict(rows=rows,actions=actions,seek=[])
    write(folder/"route.json",take)
    states=verify(rows,live)
    for target in [14,ticks[-1]]:
        step=p.call("run.seek",run=run,tick=target,expectedTick=old,requestKey=run+"/seek"+str(target))
        assert step["digest"]==next(row["digest"] for row in rows if row["tick"]==target)
        take["seek"].append(dict(tick=target,digest=step["digest"]))
        old=target
    write(folder/"route.json",take)
    return states

def produce(p,folder,batch,vehicles=None,locks=None):
    folder.mkdir()
    rev=assemble(p,batch,vehicles)
    ui=interface(p,vehicles is not None)
    dist=p.export(rev,folder.name)
    result=json.loads(subprocess.check_output([p.binary,"verify",dist],env=p.env))
    assert result["build"]==p.build
    shutil.move(str(dist),folder/p.build)
    build=dict(revision=rev,build=p.build,locks=locks or {},ui=ui)
    write(folder/"build.json",build)
    print(folder.name,p.build,flush=True)
    return build

def author(target,cloth=None,vehicles=None,*,digests=None):
    if (cloth is None)!=(vehicles is None) or (digests is None)!=(vehicles is None):
        raise ValueError("Specify both reviewed companions or omit both for the baked game.")
    with TemporaryDirectory(prefix="hill-") as folder:
        p=Project(Path(folder),"lantern")
        if vehicles:
            review(p,cloth.resolve(),vehicles.resolve(),digests=digests)
        target.mkdir(parents=True)
        batch=assets(p)
        write(target/"manifest.json",dict(stage=batch["stage"],stats=batch["stats"],checks=safeguards(p,batch)))
        builds={"baked":produce(p,target/"baked",batch)}
        if vehicles:
            _,locks=install(p,cloth.resolve(),vehicles.resolve(),digests=digests)
            builds["live"]=produce(p,target/"live",batch,vehicles.resolve(),locks)
        states={name:route(p,target/name,build) for name,build in builds.items()}
        if vehicles:
            for t,baked in states["baked"].items():
                active=states["live"][t]
                for field in ("clock","phase","observed","date","ageName","peak","distant"):
                    assert active[field]==baked[field],(t,field)
                for field in ("slot","stable","changed","bodies","parts"):
                    assert active["display"][field]==baked["display"][field],(t,field)

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("folder",type=Path)
    ap.add_argument("--cloth",type=Path)
    ap.add_argument("--vehicles",type=Path)
    ap.add_argument("--cloth-sha256")
    ap.add_argument("--vehicles-sha256")
    args=ap.parse_args()
    pins=None
    if any(v is not None for v in (args.cloth,args.vehicles,args.cloth_sha256,args.vehicles_sha256)):
        if not all((args.cloth,args.vehicles,args.cloth_sha256,args.vehicles_sha256)):
            ap.error("Live play requires both paths, --cloth-sha256 and --vehicles-sha256")
        pins=dict(cloth=args.cloth_sha256,vehicles=args.vehicles_sha256)
    author(args.folder.resolve(),args.cloth,args.vehicles,digests=pins)
