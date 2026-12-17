"""Drive the same authored launch with interchangeable water and sail providers."""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import sys

HERE = Path(__file__).resolve().parent
REGISTRY = HERE.parents[2]
sys.path.insert(0,str(REGISTRY/"tools"))
import assemble
import guestbuild as gb


def pad(first,second,fill=None):
    if fill is None:
        fill=[0]*len(first)
    return [first,second]+[fill]*10


def sail(transfer):
    sys.path.insert(0,str(REGISTRY/"plugins/cloth/cook"))
    from fabric import prepare
    from example import sheet
    anchor=dict(id="yard",group="rail",transfer=transfer)
    fabric=dict(offset=[0,3.82,-.46],wind=[0,0,-14],pressure=1.3,transfer=int(transfer=="auto"),
                advection=0,climate=[0,0,0],terrain=False)
    # Bind both clews to the lower yard. Leave the foot free between them.
    membrane=sheet(6,5,3.1,2.4)
    membrane["groups"]["rail"].extend(["0_5","6_5"])
    fabric.update(tint=[.79,.69,.49],trim=[.24,.09,.05])
    return prepare(membrane,material={"preset":"canvas"},fabric=fabric,
                   attachments=[anchor])["records"]


def compose(p, *, ocean=False, ramp=False, rig=False, transfer="auto", raised=False):
    mounts=[[0,.96 if raised else -.4,2.15],[0,-.42,2.43]]
    propeller=[7300,0,.45,0]
    rudder=[.38,.45,.48,0]
    waterjet=[14,2200,.23,2.5]
    steering=[.28,1,.08,0]
    vertical=[0,1,0]
    parts=dict(count=2,kind=pad(4,5,0),mounts=pad(*mounts),up=pad(vertical,[1,0,0],vertical),
               tuning=pad(propeller,rudder),extra=pad(waterjet,steering))
    vehicle=dict(count=4 if ramp else 0,aero=[0,0])
    if ramp:
        vehicle.update(mounts=[[x,-.065,z,.365] for z in [-1.29,1.29] for x in [-1.02,1.02]]
                       +[[0,0,0,.365]]*8)
    components=dict(vehicles=dict(Vehicle=vehicle,Parts=parts))
    if ocean:
        components["ocean"]=dict(Hull=dict(bowMinusZ=True))
    if rig:
        components["cloth"]=sail(transfer)
    body=dict(kind="dynamic",mass=2750,shape=dict(type="box",halfExtents=[1,.6,2.45]),
              canSleep=False,buoyancy=0 if ocean else 2,terrain=False,
              linearDamping=0,angularDamping=0)
    current=[.18,-.38]
    sea=dict(level=0,wind=[2,-2],weather=0,fetch=1000,current=current,
             swellA=[1,0,.044,12],swellB=[0,1,.012,8],seed=12,sources=511,foamLife=1)
    spec=dict(ramp=ramp,current=current,body=body,components=components)
    yard=components["cloth"]["Anchors"]["ids"][0] if rig else None
    params=dict(mounts=mounts,sea=sea,ramp=ramp,yard=yard,transfer=transfer)
    game="const marine="+json.dumps(params)+"\n"+(HERE/"boat.game.psy").read_text()
    revision=assemble.script(p,list(components),(HERE/"boat.psy").read_text(),game,dict(spec=spec))
    # The blank project ships its own generic screen. Give the launch a
    # portable, remappable panel through the public project interface.
    sys.path.insert(0,str(Path(os.environ["ENGINE_HOME"])/"scripts"))
    from author import with_libraries
    ui=HERE/"boat.ui"
    interface=json.loads((ui/"config.json").read_text())
    interface["initial"].update(rig=rig,ramp=ramp)
    interface.update(jsx=with_libraries(ui/"game.jsx"),css=with_libraries(ui/"game.css"))
    return p.call("ui.set",base=revision,requestKey="wheelhouse",source=interface)["revision"]


def track(p,name,marks,path):
    run=p.call("run.start",build=p.build,requestKey=name+"/run")["run"]
    for t,inputs in path:
        command=dict(id="change"+str(t),tick=t,action="input",input=inputs)
        p.call("run.input",run=run,command=command,expectedTick=0,requestKey=name+"/kbd"+str(t))
    rows=[]
    tick=0
    for t in marks:
        result=p.call("run.step",run=run,expectedTick=tick,ticks=t-tick,requestKey=name+"/"+str(t))
        assert result["tick"]==t, result.get("failure")
        state=p.call("play.inspect",run=run)["state"]
        assert state["issues"]==0,state
        rows.append(dict(tick=t,digest=result["digest"],state=state))
        tick=t
    p.call("run.stop",run=run,expectedTick=tick,requestKey=name+"/stop")
    return rows
CASES = {
    "bay":{},
    "ocean":{"ocean":True},
    "bay-up":{"raised":True},
    "ocean-up":{"ocean":True,"raised":True},
    "ramp":{"ocean":True,"ramp":True},
    "canvas":{"ocean":True,"rig":True},
    "canvas-loose":{"ocean":True,"rig":True,"transfer":"none"},
    "canvas-relay":{"ocean":True,"rig":True,"transfer":"script"},
}


def recipe(name):
    opts=CASES[name]
    forward=dict(ahead=1)
    if opts.get("ramp"):
        keys=[(50,forward),(196,dict(ahead=1,view=1)),(198,forward),
              (281,dict(ahead=1,view=1)),(283,forward),(358,dict(ahead=1,view=1)),(360,forward)]
        ticks=[2,36,120,180,210]+list(range(220,310,4))+[314,355,400]
    elif opts.get("rig"):
        # These routes have no powered drive bindings.
        keys=[(61,dict(view=1)),(65,{}),(138,dict(view=1)),(140,{}),
              (208,dict(view=1)),(210,{})]
        ticks=[2,3,4,10,30,60,84,120,145,185,210,240]
    else:
        keys=[(110,forward),(178,dict(ahead=1,view=1)),(180,forward),
              (236,dict(starboard=1,view=1)),(238,dict(starboard=1)),
              (277,dict(view=1)),(279,{})]
        ticks=[2,36,67,109,113,166,190,216,235,242,253,269,290,325]
    return keys,ticks


def build(folder,name,keep):
    out=folder/name
    out.mkdir(parents=True)
    opts=CASES[name]
    keys,ticks=recipe(name)
    with gb.sandbox() as p:
        rev=compose(p,**opts)
        dist=p.export(rev)
        rows=track(p,"crossing",ticks,keys)
        commands=[dict(id="change"+str(t),tick=t,action="input",input=k) for t,k in keys]
        doc=dict(build=p.build,revision=rev,commands=commands,checkpoints=rows,
                 lock=p.call("plugin.package.list")["lock"],options=opts)
        gb.write(out/"route.json",doc)
        if keep:
            shutil.copytree(dist,out/"web")
            gb.write(out/"author.json",dict(build=p.build,revision=rev,
                export=str((out/"web").resolve()),scenario=dict(name=name,**opts)))
        print(name,rows[-1]["state"]["range"],flush=True)
    return doc
def evidence(folder):
    def trace(label):
        case=json.loads((folder/label/"route.json").read_text())
        states={row["tick"]:row["state"] for row in case["checkpoints"]}
        assert states[max(states)]["view"]==3,label
        for tick,row in states.items():
            assert row["tick"]==tick-1 and row["issues"]==0,(label,tick,row)
            if row["medium"]:
                assert row["stamp"]==tick-2,(label,tick,row)
        return states

    summary={}
    for name,medium in (("bay",3),("ocean",4)):
        wet,raised=trace(name),trace(name+"-up")
        assert all(r["medium"]==medium for r in wet.values())
        assert all(r["wet"]>.8 for r in wet.values())
        assert wet[109]["thrust"]==0 and wet[109]["range"][2]<5.99
        assert wet[109]["velocity"]==raised[109]["velocity"]
        assert wet[109]["range"]==raised[109]["range"]
        assert wet[113]["thrust"]>6500 and wet[235]["thrust"]>4000
        assert all(r["wet"]==0 and r["thrust"]==0 for r in raised.values())
        assert wet[235]["range"][2]<raised[235]["range"][2]-2
        # Flow alone at the rudder. No propeller wash after cutoff.
        assert wet[242]["thrust"]==0 and wet[242]["rudder"][0]<-400
        yaw=wet[325]["heading"]-wet[235]["heading"]
        assert yaw<-.03
        summary[name]=dict(neutralZ=wet[109]["range"][2]-6,
            thrustN=wet[113]["thrust"],emergedN=raised[113]["thrust"],
            rudderN=wet[242]["rudder"][0],turnDegrees=math.degrees(yaw))
    slope=trace("ramp")
    def load(r):
        return sum(w[2] for w in r["wheels"])
    afloats=[t for t,r in slope.items() if r["thrust"]>3500 and r["contacts"]==0 and r["lift"][1]>10000]
    mixed=[t for t,r in slope.items() if load(r)>500 and r["lift"][1]>500 and r["thrust"]>500]
    part=[t for t,r in slope.items() if .15<r["wet"]<.86 and r["thrust"]>0]
    landed=[t for t,r in slope.items() if load(r)>18500 and r["thrust"]==r["volume"]==0 and r["contacts"]==4]
    assert afloats and len(mixed)>4 and part and landed
    assert max(afloats)<min(mixed)<min(part)<min(landed)
    assert slope[400]["range"][1]>2.1 and slope[400]["range"][2]<-18
    summary["ramp"]=dict(mixedTicks=mixed,partialTicks=part,landedTicks=landed,
           loads=[dict(tick=t,tyresN=load(r),buoyancyN=r["lift"][1],thrustN=r["thrust"],
                 immersion=r["wet"],contacts=r["contacts"],provider=r["medium"]) for t,r in slope.items()])

    direct,cold,relay=map(trace,["canvas","canvas-loose","canvas-relay"])
    for track in (direct,cold,relay):
        assert all(r["thrust"]==r["throttle"]==0 and r["lineTick"]==t-1 for t,r in track.items())
    assert all(r["automatic"] and r["transfer"] for r in direct.values())
    assert all(not r["automatic"] for track in (cold,relay) for r in track.values())
    # The script samples the committed previous tick. Direct transfer is on
    # the first physics step. A submitted load is applied on the next one.
    # Every other input and load is identical through that handoff.
    def inferred(track,tick):
        a,b=track[tick],cold[tick]
        return [(x-y)*2750*60 for x,y in zip(a["velocity"],b["velocity"])]
    force=direct[2]["sail"]
    assert relay[2]["sail"]==cold[2]["sail"]==force
    assert relay[2]["velocity"]==cold[2]["velocity"]
    auto,sent=inferred(direct,2),inferred(relay,3)
    for vec in [auto,sent]:
        assert math.dist(force,vec)<.05,(force,vec)
    assert math.dist(direct[240]["range"],cold[240]["range"])>1
    assert math.dist(direct[240]["range"],relay[240]["range"])<.08
    summary["sail"]=dict(loadN=force,automaticN=auto,scriptedN=sent,
        propulsionN=direct[240]["thrust"],directPosition=direct[240]["range"],
        scriptedPosition=relay[240]["range"],disconnectedPosition=cold[240]["range"])
    gb.write(folder/"loads.json",summary)
    print("Marine cases passed",summary["sail"],flush=True)
    return summary
def main():
    import subprocess
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--case",choices=list(CASES))
    parser.add_argument("--browser",choices=("standard","compact","both"))
    parser.add_argument("--audit",action="store_true",help="Reuse exported cases")
    args=parser.parse_args()
    for name in ([args.case] if args.case else CASES):
        export=name in {"bay","ocean","canvas","ramp"} or bool(args.case)
        if not args.audit:
            build(args.folder,name,export)
        if args.browser and export:
            subprocess.run(["node",HERE/"capture.mjs",args.folder/name,args.browser],check=True)
    if not args.case:
        evidence(args.folder)


if __name__=="__main__":
    main()
