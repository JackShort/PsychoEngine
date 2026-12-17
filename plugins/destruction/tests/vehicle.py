"""Disconnect one powered module while the vehicle turns, with a single body owner."""
from game import *
from asteroid import errors,moment
from bind import rotate
from solid import cross,plus,sub,scale
import math
import argparse

VEHICLES=ROOT.parent/"vehicles/recipes"
RECIPE=dict(body="tug",mass=900,halfExtents=[.72,.45,1.4],gravityScale=0,aero=[0,0],
    required=["vehicle.thrusters","vehicle.separation"],parts={
        "pod":dict(type="thruster",at=[1.7,0,0],mass=100,solid=[.29,.29,.775],
                   release="drivePod",maxForceN=500,rise=0,input="right",
                   visual={"id":"attachedPod"})})


def assembly(p):
    catalog={x.stem:json.loads(x.read_text()) for x in VEHICLES.glob("*.json")}
    program=(VEHICLES/"author.psy").read_text()+"\n"+(VEHICLES/"resolve.psy").read_text()
    args=dict(recipe=RECIPE,schema=catalog.pop("schema"),presets=catalog,action="resolve")
    item=p.call("script.run",source=program,input=args,requestKey="rig")["result"]
    assert item["ok"],item
    return item


GAME="""
function step(f){
 const actors={},s=f.state
 const v=f.extension("vehicles"),x=f.extension("destruction")
 const d=x.methods,{target,revision}=collection
 const assembly=destructionStep(f,collection,actors,x)
 if(f.tick===1)v.methods.setInputs("drive",{target:"tug",owner:1,id:MODULE_ID,value:[1,0]})
 if(f.tick===60 || f.tick===68)d.detach("panel",{target,revision,group:1,cause:304,request:1})
 if(assembly.changing){
    v.methods.detach("motor",{target:"tug",wheel:false,owner:1,id:MODULE_ID})
    s.swaps=(s.swaps||0)+1
 }
 if(f.tick===72)v.methods.setInputs("late",{target:"tug",owner:1,id:MODULE_ID,value:[1,0]})
 for(const key of ["late","drive","panel","motor"])if(f.results[key])s[key]=f.results[key]
 const info=d.inspect({target})
 s.events=s.events||[]
 while(s.events.length<info.sequence&&s.events.length<20)s.events.push(d.event({target,sequence:s.events.length+1}))
 const part=v.read("tug","Parts")
 s.motorEvents=v.read("tug","Vehicle").sequence
 s.force=part.state[0][2]
 s.active=part.active
 const a=f.actors.tug.translation,b=f.actors.drivePod.translation
 const aim=a.map((v,i)=>(v+b[i])*.5)
 const zoom=1+Math.hypot(...a.map((v,i)=>v-b[i]))*.15
 return {actors,camera:{target:aim,eye:aim.map((v,i)=>v+[4.4,3.1,4.5][i]*zoom),fov:40}}
}
return {step}
"""
EXTRAS="""
const hull=(translation,size,color)=>({kind:"box",translation,size,color,bevel:.027})
const pieces=[
 hull([0,0,0],[1.44,.9,2.8],"#142433"),hull([0,.52,-.03],[1.32,.2,2.3],"#d1cbbb"),
 hull([0,.62,-.6],[1.1,.2,.72],"#365775"),hull([1.07,0,0],[.69,.28,.42],"#d1cbbb"),
 hull([0,0,-1.45],[1.26,.63,.21],"#d38d32")]
for(const sign of [-1,1]){
 for(let i=0;i<5;i++)pieces.push(hull([.73*sign,0,-1+i*.52],[.095,.79,.27],"#b48242"))
}
parts("tug",[0,0,0],pieces,{Driver:{},Body:BODY})
"""
def scene(p,scoped=False):
    rig=assembly(p)
    game=GAME.replace("MODULE_ID",str(rig["actor"]["bindings"]["pod"]["id"]))
    size=[.58,.58,1.55]
    source=dict(kind="box",size=size,material="anodized")
    asset,_=prepare(dict(id="bay",source=source,material="metal",
        properties=dict(density=100/math.prod(size)),
        anchors=[dict(group="bay",target="tug")]))
    b=binding(asset,rest=[1.7,0,0],motion="query" if scoped else "snapshot",mask=2,holder_ids=dict(bay="attachedPod"),
              release_ids={1:"drivePod"},body=dict(terrain=False,gravityScale=0.))
    mounts=[dict(op="component.set",entity="tug",component="Extensions",
                 value=dict(vehicles=rig["components"]))]
    body=dict(rig["body"],velocity=[.38,0,-.6],terrain=False)
    extra=EXTRAS.replace("BODY",json.dumps(body,separators=(",",":")))
    shape=dict(kind="group",parts=[
        dict(kind="box",translation=[0,0,0],size=size,color="#c4812d",bevel=.026),
        dict(kind="box",translation=[0,0,.76],size=[.61,.61,.12],color="#0d2734"),
        dict(kind="box",translation=[0,0,.83],size=[.4,.4,.03],color="#7cabcf",emission=.25),
        *[dict(kind="box",translation=[0,0,z],size=[.61,.61,.18],color="#e2dfca",bevel=.023)
           for z in [-.42,.35]]])
    options=dict(play=dict(physics=dict(gravity=[0,0,0])))
    if scoped:options["play"]["sdk"]=dict(version=1,actorView=dict(fields=["translation"],components=[]))
    rev=world(p,b,game,names=["vehicles"],extras=extra,bindings=mounts,
              visuals=dict.fromkeys(b["actors"],shape),
              options=options)
    return asset,b,rev
def exercise(out=None,*,scoped=False,profile=None):
    with gb.sandbox() as p:
        a,b,rev=scene(p,scoped)
        run=start(p,rev,out)
        rows=[]
        t=0
        for tick in [1,20,58,60,61,62,68,72,73,94,130,200]:
            row=step(p,run,t,tick)
            t=tick
            observed=bodies(p,run)
            row["owners"]=verify_owners(b,observed)
            ids=["attachedPod" if tick<61 else "drivePod"]
            assert row["owners"]==ids
            tug=observed["tug"]
            assert tug["mass"]==(1000 if tick<61 else 900)
            row["motion"]={k:observed[k] for k in ids}
            row["tug"]=tug
            row["moment"]=moment(observed,["tug"]+([] if tick<61 else ["drivePod"]))
            mount=plus(tug["translation"],rotate(tug["rotation"],[1.7,0,0]))
            if tick in [60,61,200]:
                hits=p.call("physics.query",run=run,query=dict(type="ray",origin=plus(mount,[0,1,0]),
                             direction=[0,-1,0],distance=2))["hits"]
                at_mount=[hit["id"] for hit in hits]
                assert at_mount==(ids if tick<200 else []),(tick,hits)
                row["actorsAtMount"]=at_mount
            rows.append(row)
        table={item["tick"]:item for item in rows}
        old=table[60]["tug"]
        assert old["angularVelocity"][1]>.3 and table[60]["state"]["force"]>100
        x=table[61]["motion"]["drivePod"]
        offset=rotate(old["rotation"],[1.53,0,0])
        expected=plus(old["velocity"],cross(old["angularVelocity"],offset))
        dv=math.dist(expected,x["velocity"])
        dw=math.dist(old["angularVelocity"],x["angularVelocity"])
        assert max(dv,dw)<.00001,(dv,dw)
        residuals=errors(table[60]["moment"],table[61]["moment"])
        assert max(residuals.values())<.001,residuals
        s=rows[-1]["state"]
        assert s["late"]["code"]==3 and not s["late"]["accepted"]
        assert s["motor"]["accepted"] and s["swaps"]==s["motorEvents"]==1
        assert [e["tick"] for e in s["events"] if e["kind"]==2]==[61]
        for row in rows:
            if row["tick"]>61:
                assert row["state"]["force"]==0 and not row["state"]["active"]&1
                assert row["motion"]["drivePod"]["velocity"]==x["velocity"]
        projection_profile(p,run,t,profile)
        stop(p,run,t)
        if out:
            route(p,out,rev,rows,dict(ids=list(b["actors"]),captures=[1,58,61,94,130,200]))
        print("Single actuator release",dv,dw,residuals)
        return rows


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--scoped",action="store_true")
    args=parser.parse_args()
    exercise(args.out,scoped=args.scoped)
