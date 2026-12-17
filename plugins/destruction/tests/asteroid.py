"""Free cluster breakup. Measure total angular momentum about a fixed origin."""
from game import *
from bind import rotate,compose
from solid import sub,plus,cross,scale,length
import argparse
import math
import copy

GAME="""
function step(f){
 const s=f.state,x=f.extension("destruction"),d=x.methods
 const {target,revision}=collection
 const actors={}
 const stage=destructionStep(f,collection,actors,x)
 const info=d.inspect({target})
 if(f.tick===32||f.tick===44)d.detach("primary",{target,revision,request:1,group:3,cause:55})
 if(f.tick===61)d.detach("secondary",{target,revision,request:2,group:1,cause:56})
 if(f.results.primary)s.first=f.results.primary
 if(f.results.secondary)s.second=f.results.secondary
 if(stage.changing)s.handoff={tick:f.tick,activated:stage.activated,retired:stage.retired}
 s.events=s.events||[]
 while(s.events.length<info.sequence&&s.events.length<48){
   s.events.push(d.event({target,sequence:s.events.length+1}))
 }
 s.status=info
 return {actors}
}
return {step}
"""
def moment(actors,owners):
    linear=angular=(0.,0.,0.)
    mass=0.
    for name in owners:
        x=actors[name]
        c=x["worldCenterOfMass"]
        spin=x["angularVelocity"]
        v=scale(x["velocity"],x["mass"])
        q=compose(x["rotation"],x.get("inertiaOrientation",[0,0,0,1]))
        local=rotate((*scale(q,-1.),q[3]),spin)
        body=tuple(i*w for i,w in zip(x["inertia"],local))
        linear=plus(linear,v)
        angular=plus(angular,plus(cross(c,v),rotate(q,body)))
        mass+=x["mass"]
    return dict(kg=mass,linear=linear,angular=angular)


def errors(a,b):
    result=dict(mass=abs(b["kg"]/a["kg"]-1.))
    for name in ["linear","angular"]:
        assert length(a[name])>1
        result[name]=length(sub(a[name],b[name]))/length(a[name])
    return result


def setup(oblique=False,shape_call=None,scoped=False):
    a,_=prepare(dict(id="meteor",source=dict(kind="box",size=[4,1.3,.8]),
        fracture=dict(pattern="planar",spacing=1.16 if oblique else 1.,
                      grain=[1,.34,.08] if oblique else [1,0,0]),material="metal",
        clusters=[dict(id="port",members=["meteor.slab0","meteor.slab1"]),
                  dict(id="starboard",members=["meteor.slab2","meteor.slab3"]),
                  dict(id="whole",members=["port","starboard"])]))
    cfg=binding(a,free=True,motion="query" if scoped else "snapshot",velocity=[1.7,.41,-1.1],spin=[.3,.7,1.1],
                rest=[-.7,2.6,.25],rotation=[.12,-.36,.24,math.sqrt(1-.2016)],
                body=dict(gravityScale=0.,terrain=False),mask=0xffffffff if shape_call else 1,
                collision="convex" if shape_call else "bounds",shape_call=shape_call)
    assert cfg["allConnectedSubsets"] and cfg["slots"]==10
    return a,cfg
def exercise(folder=None,*,author=None,oblique=False,convex=False,scoped=False,profile=None):
    with gb.sandbox() as p:
        a,b=setup(oblique,p.call if convex else None,scoped)
        if convex:
            if author is None:
                from publish import publish
                author=publish
            for key,piece in b["actors"].items():
                assert piece["body"]["shape"]["type"]=="convex",key
                assert abs(b["publication"][key]["excessRatio"])<2e-6
        visuals=author(p,a,b["publication"])["visuals"] if author else None
        options=dict(eye=[5,5,7],focus=[1.6,3,-1])
        if scoped:options["play"]=dict(sdk=dict(version=1,actorView="none"))
        rev=world(p,b,GAME,visuals=visuals,options=options)
        run=start(p,rev,folder)
        t=0
        rows=[]
        samples={}
        for tick in [1,31,32,33,34,45,60,61,62,63,79,112]:
            row=step(p,run,t,tick)
            t=tick
            observed=bodies(p,run)
            owners=verify_owners(b,observed)
            if convex:
                rows_q=p.call("play.actors",run=run,limit=256,fields=["inertiaOrientation"])
                for row_q in rows_q["rows"]:
                    if row_q["id"] in owners:
                        observed[row_q["id"]]["inertiaOrientation"]=row_q["inertiaOrientation"]
            assert len(owners)==(1 if tick<33 else 2 if tick<62 else 3),(tick,owners)
            row["owners"]=owners
            row["motion"]={k:observed[k] for k in owners}
            samples[t]=row["momenta"]=moment(observed,owners)
            rows.append(row)
        changes=[errors(samples[a],samples[a+1]) for a in (32,61)]
        assert all(max(delta.values())<=.001 for delta in changes),changes
        events=rows[-1]["state"]["events"]
        assert [x["tick"] for x in events if x["kind"]==1]==[33,62]
        assert len({x["id"] for x in events})==len(events)
        projection_profile(p,run,t,profile)
        stop(p,run,t)
        if folder:
            route(p,folder,rev,rows,dict(ids=list(b["actors"]),captures=[1,32,33,62,112]))
            gb.write(folder/"errors.json",changes)
            if convex:gb.write(folder/"colliders.json",b["publication"])
        print("Two isolated splits",changes)
        return rows


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--oblique",action="store_true")
    parser.add_argument("--convex",action="store_true")
    parser.add_argument("--scoped",action="store_true")
    args=parser.parse_args()
    exercise(args.out,oblique=args.oblique,convex=args.convex,scoped=args.scoped)
