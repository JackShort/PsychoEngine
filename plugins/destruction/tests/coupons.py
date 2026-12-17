"""Same damage fields on four material coupons. Gold marks a released owner."""
import argparse
import math
from game import *
from bonds import PRESETS

STRIKE="""
function step(f){
 const x=f.extension("destruction"),d=x.methods
 const actors={},s=f.state,t=f.tick
 for(const [key,row] of Object.entries(samples)){
    const c=row.controller,{target,revision}=c
    const bond=Object.values(c.bonds)[0]
    const transfer=destructionStep(f,c,actors,x)
    const ob=s[key]
    if(t===1){
       ob.weights=[]
       for(const spec of [{shape:1},{shape:2},{shape:3},{shape:4},{shape:1,world:true}]){
         const point=spec.world?splitPlus(c.rest,[.25,0,0]):[.25,0,0]
         const q=d.select({target,bond,point,falloff:1,...spec,extent:spec.shape===3?[.5,0,0]:[.5,.5,.5]})
         ob.weights.push(q.weights[0])
       }
    }
    if(t===3||t===4||t===8){
      const n=t===4?3:t
      d.apply(key,{target,revision,bond,request:n,amount:row.dose,mode:row.mode,cause:n+10})
    }
    if(f.results[key])ob.replies.push(f.results[key])
    if(transfer.changing)ob.swaps.push(t)
    ob.link=d.connection({target,bond})
    const through=d.inspect({target}).sequence
    while(ob.events.length<through){
       const entry=d.event({target,sequence:ob.events.length+1})
       if(!entry.available)throw Error("Missing material event")
       ob.events.push(entry)
    }
 }
 return {actors}
}
return {step}
"""
def prepare_bench():
    items={}
    measures={}
    replies={}
    records={}
    pieces={}
    extra=[]
    for i,material in enumerate(["glass","metal"]):
        for mode,dose in enumerate((.115,.25)):
            name=f"{material}{mode}"
            asset,_=prepare(dict(id=name,material=material,source=dict(kind="box",size=[2,1,.4]),
                  fracture=dict(pattern="planar",spacing=1.),anchors=[dict(group=name+".slab0")]))
            b=binding(asset,rest=[-1.18+2.36*i,2.22-1.37*mode,0])
            ctl=b["controller"]
            if items:extra.append('entity("'+name+'",[0,0,0],{Driver:{receive:true}})')
            items[name]=b
            measures[name]=dict(controller=ctl,material=material,mode=mode,dose=dose)
            replies[name]=dict(events=[],swaps=[],replies=[])
            records.update(b["records"])
            for key,part in b["actors"].items():
                assert key not in pieces
                half=part["body"]["shape"]["halfExtents"]
                tint="#519fba" if material=="glass" else "#4d5b71"
                color=tint if part["body"]["kind"]=="kinematic" else "#e7983b"
                part["visual"]=dict(kind="box",size=[2*x for x in half],bevel=.016,color=color)
                pieces[key]=part
    extra.append("""
shape("slate",[0,1.54,-.39],{kind:"box",size:[5.2,3.2,.19],bevel:.065,color:"#1c2635"})
for(let i=0;i<3;i++)shape("rail"+i,[0,.28+i*1.33,-.04],
 {kind:"box",size:[4.81,.052,.39],bevel:.013,color:"#b4af9e"})
""")
    first=next(iter(items.values()))
    merged=dict(controller=first["controller"],records=records,actors=pieces)
    source="const samples="+json.dumps(measures,separators=(",",":"))+"\n"+STRIKE
    return merged,items,measures,source,"\n".join(extra),replies


def check(rows,measures):
    changes=0
    for key,setting in measures.items():
        state=rows[18]["state"][key]
        material=setting["material"]
        mode=setting["mode"]
        profile=PRESETS[material]
        threshold=profile["resistance"]*math.sqrt(.4)
        dose=setting["dose"]
        retained=dose*(1+profile["retention"]) if mode==0 else 0.
        assert math.dist(state["weights"],[.5,.5,.5,.75,.5])<1.e-5
        assert len(state["replies"])==3 and state["replies"][0]==state["replies"][1]
        after_release=material=="glass" and mode==1
        assert [r["code"] for r in state["replies"]]==[0,0,5 if after_release else 0],state["replies"]
        assert [r["accepted"] for r in state["replies"]]==[True,True,not after_release]
        a,b=[rows[t]["state"][key]["link"] for t in (4,5)]
        assert a["retained"]==b["retained"] and a["at"]==3
        assert abs(a["threshold"]-threshold)<1.e-5 and abs(a["input"]-dose)<1.e-6
        link=state["link"]
        assert abs(link["retained"]-retained)<1.e-6
        when=9 if mode==0 else 4
        expected=[when] if material=="glass" else []
        assert state["swaps"]==expected,(key,state["swaps"])
        events=[(e["tick"],e["cause"]) for e in state["events"] if e["kind"]==1]
        assert events==[(t,t+9) for t in expected],events
        changes+=len(events)
    assert changes==2
def test(out):
    merged,items,measures,source,extra,replies=prepare_bench()
    with gb.sandbox() as p:
        rev=world(p,merged,source,extras=extra,state=replies,options=dict(
            eye=[.2,1.65,6.3],focus=[0,1.55,0],fov=36,play=dict(physics=dict(gravity=[0,0,0]))))
        run=start(p,rev,out)
        t=0
        rows={}
        captures=[1,4,9,18]
        rays={}
        for end in (1,2,3,4,5,6,8,9,10,12,18):
            row=step(p,run,t,end)
            t=end
            observed=bodies(p,run)
            owners=[k for b in items.values() for k in verify_owners(b,observed)]
            row.update(owners=owners,motion={k:observed[k] for k in owners})
            assert all(max(map(abs,observed[k]["velocity"]+observed[k]["angularVelocity"]))==0 for k in owners)
            if t in captures:
                rays[str(t)]=row["sensors"]={}
                for key,record in measures.items():
                    origin=list(record["controller"]["rest"])
                    origin[0]+=.5
                    origin[2]+=2
                    query=dict(type="ray",origin=origin,direction=[0,0,-1],distance=3,
                               filter=dict(terrain=False))
                    hits=p.call("physics.query",run=run,query=query)["hits"]
                    free=record["material"]=="glass" and t>=(9 if record["mode"]==0 else 4)
                    name=key+(".piece2" if free else ".pin1")
                    assert [x["id"] for x in hits]==[name] and name in owners
                    assert abs(hits[0]["distance"]-1.8)<.0001
                    row["sensors"][key]=dict(query=query,hits=hits)
            rows[t]=row
            if t==5:
                snap=p.call("run.snapshot",run=run,expectedTick=t,requestKey="impact")["snapshot"]
        check(rows,measures)
        p.call("run.restore",run=run,expectedTick=t,snapshot=snap,requestKey="back")
        again=step(p,run,5,18,key="repeat")
        assert again["digest"]==rows[18]["digest"]
        stop(p,run,18)
        if out: route(p,out,rev,list(rows.values()),dict(ids=sorted(merged["actors"]),captures=captures,rays=rays))
        for key in measures: print(key,rows[t]["state"][key]["swaps"])

if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    test(args.parse_args().out)
