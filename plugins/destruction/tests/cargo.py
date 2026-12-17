"""Release a rotating timber in waves. Verify displacement and authority around each split."""
from game import *
from publish import publish
import argparse
import math
from asteroid import moment

CODE="""
function step(f){
 const s=f.state,t=f.tick,x=f.extension("destruction"),o=f.extension("ocean")
 const d=x.methods,m=o.methods,{target,revision}=collection,actors={}
 const stage=destructionStep(f,collection,actors,x)
 if(stillStart&&t===1)m.configure("calm",{level:0,wind:[0,0],weather:0,current:[0,0],fetch:1100,
    swellA:[0,0,0,10],swellB:[0,0,0,10],seed:12,sources:511,foamLife:1})
 if(t===(stillStart?2:1))m.configure("sea",{level:0,wind:[2,-2],weather:0,current:[.06,.12],fetch:1100,
    swellA:[1,0,.046,12],swellB:[0,1,.018,8],seed:12,sources:511,foamLife:1})
 if(t===56)d.detach("seam",{target,revision,request:1,group:cutGroups[0],cause:55})
 if(t===119)d.detach("end",{target,revision,request:2,group:cutGroups[1],cause:56})
 for(const [key,value] of Object.entries(f.results))if(value&&"accepted" in value)s.receipts[key]=value
 const readings={}
 if(coupled)for(const id of Object.keys(collection.bodies)){
    const {geometry,displacement,center,capacity,buoyancy,dragForce,moment}=o.read(id,"Piece")
    if(geometry)readings[id]={geometry,displacement,center,capacity,buoyancy,dragForce,moment}
 }
 s.forces=readings
 s.impulses=m.status({}).impulses
 return {actors}
}
return {step}
"""

def scene_script(mode,groups,*,still=False):
    parameters=dict(coupled=mode!="none",stillStart=still,cutGroups=groups)
    return "const {coupled,stillStart,cutGroups}="+json.dumps(parameters)+"\n"+CODE


def assembly(p,mode):
    a,_=prepare(dict(id="timber",source=dict(kind="box",size=[4.6,.75,1.]),
        fracture=dict(pattern="planar",spacing=1.3,grain=[1,.27,.115]),material="wood"))
    b=binding(a,free=True,motion="query",collision="convex",shape_call=p.call,mask=0xffffffff,
        body=dict(buoyancy=0,gravityScale=1,terrain=False,canSleep=False),
        rest=[-.5,1.12,.15],rotation=[0,-.14,-.042,math.sqrt(1-.14**2-.042**2)],
        velocity=[.32,-.4,-.10],spin=[-.15,.08,.21])
    assert len(a["parts"])==4 and b["allConnectedSubsets"] and b["slots"]==10
    visuals=publish(p,a,b["publication"])["visuals"]
    mounts={}
    for key,actor in b["actors"].items():
        x,y,z=actor["at"]
        actor["at"]=[x,y+3,z]
        if mode=="none":continue
        piece={}
        if mode=="column":
            body=actor["body"]
            shape=body["shape"]
            row=p.call("geometry.convex",items=[dict(shape=shape,mass=body["mass"])])["rows"][0]
            half=[.5*(max(v)-min(v)) for v in zip(*shape["vertices"])]
            piece=dict(model=1,halfExtents=half,column=[*row["centroid"],row["volume"]])
        mounts[key]=dict(ocean=dict(Piece=piece))
    options=dict(eye=[2.8,1.45,4.5],focus=[.18,.19,0],fov=36,
        environment=dict(sun=[-.63,.24,-.59],clouds=.24,wind=1,rain=0,vegetation=0,sunStrength=3.5),
        play=dict(sdk=dict(version=1,actorView="none",preserveF32=True)))
    terrain=dict(form="flat",water="sea",elevation=-3,hydrology=dict(bodies=[
         dict(id="bay",kind="ocean",height=0,flow=[0,0],drag=0)]))
    rev=world(p,b,scene_script(mode,[3,1]),options=options,
              terrain=terrain,names=["ocean"],companions=mounts,visuals=visuals,state=dict(receipts={}))
    return a,b,rev

def balance(previous,current):
    """Compare the actual change in momentum with external impulses.

    Contacts between timber sections are internal. All other collisions
    and external forces except gravity and fluid forces are disabled.
    """
    before,after=previous["moment"],current["moment"]
    observed=[y-x for x,y in zip(before["linear"],after["linear"])]
    expected=[(sum(f["buoyancy"][i]+f["dragForce"][i] for f in current["loads"].values())
              -(9.81*after["kg"] if i==1 else 0.))/60 for i in range(3)]
    residual=math.dist(observed,expected)
    # 0.01 N s is about 27 parts per million of the timber's weight impulse.
    assert residual<.01,(current["tick"],residual,expected,observed)
    return dict(observed=observed,expected=expected,error=residual)


def trial(p,folder,mode,builder=assembly):
    a,b,rev=builder(p,mode)
    run=start(p,rev,folder)
    t=0
    rows=[]
    for end in (1,2,5,21,22,30,40,54,55,56,57,58,59,60,78,98,118,119,120,121,122,150,180,210,240,270):
        snap=step(p,run,t,end)
        t=end
        body=bodies(p,run)
        owners=verify_owners(b,body)
        frames=p.call("play.actors",run=run,limit=256,fields=["inertiaOrientation"])
        for record in frames["rows"]:
            if record["id"] in owners:
                body[record["id"]]["inertiaOrientation"]=record["inertiaOrientation"]
        forces=snap["state"]["forces"]
        snap["owners"]={k:body[k] for k in owners}
        assert len(owners)==(1 if t<57 else 2 if t<120 else 3)
        snap["moment"]=moment(body,owners)
        snap["maximum"]=a["intact"]["volume"]
        snap["loads"]=check_loads(p,run,mode,b,snap)
        assert abs(snap["moment"]["kg"]-a["intact"]["mass"])<.001
        if rows and rows[-1]["tick"]+1==t:
            snap["impulse"]=balance(rows[-1],snap)
            observed=rows[-1]["loads"]
            assert set(forces)==set(observed),(t,forces,observed)
            for id,reading in forces.items():
                for k,v in reading.items():
                    assert v==observed[id][k],(t,id,k,v,observed[id][k])
        if t==56:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="fall")["snapshot"]
        snap["massHeight"]=sum(body[k]["mass"]*body[k]["worldCenterOfMass"][1]for k in owners)/a["intact"]["mass"]
        print(mode,t,owners,round(snap["massHeight"],4),list(forces),round(sum(f["displacement"] for f in forces.values()),5),flush=True)
        rows.append(snap)
    assert all(snap["state"]["receipts"][k]["accepted"]for k in ("sea","seam","end")),snap["state"]
    if mode=="none":
        assert rows[-1]["massHeight"]< -2,rows[-1]["massHeight"]
    else:
        assert abs(rows[-1]["massHeight"])<.7
        assert sum(r["displacement"] for r in rows[-1]["loads"].values())>1.
    metrics=[]
    for tick in (60,180,255):
        view=p.call("run.profile",run=run,center=tick,radius=60 if tick<255 else 15)
        metrics.append(dict(selection=view["selection"],measurements={k:v for k,v in view["metrics"].items()
                     if k.startswith(("extension.ocean.","extension.destruction.")) and
                     (k.endswith(("Physics",".stepMs",".fuel",".fuelUsed")))}))
    p.call("run.restore",run=run,expectedTick=t,snapshot=save,requestKey="return")
    t=56
    restored=[]
    for prior in rows:
        at=prior["tick"]
        if at<=56 or at>122:continue
        observed=step(p,run,t,at,key="again")
        t=at
        assert observed["digest"]==prior["digest"]
        restored.append(t)
    stop(p,run,t)
    if folder:
        route(p,folder,rev,rows,dict(ids=list(b["actors"]),captures=[1,30,56,57,120,180,270]))
        gb.write(folder/"cost.json",dict(metrics=metrics,restored=restored))
    return rows


def check_loads(p,run,mode,b,snap):
    measured={}
    current=p.call("play.actors",run=run,limit=256,fields=["extensions"])
    assert not current["truncated"]
    seen=0
    for entry in current["rows"]:
        id=entry["id"]
        if id not in b["actors"]:continue
        seen+=1
        assert b["actors"][id]["body"]["buoyancy"]==0
        inputs=entry["extensions"]
        assert inputs["destruction"]["Node"]["members"]==b["controller"]["bodies"][id]["members"]
        if mode=="none":
            assert "ocean" not in inputs
            continue
        piece=inputs["ocean"]["Piece"]
        active=id in snap["owners"]
        compound=b["actors"][id]["body"]["shape"]["type"]=="compound"
        code=(12 if mode=="column" else 11) if compound else (8 if mode=="column" else 2)
        geometry=code if active else 0
        assert piece["geometry"]==geometry,(id,snap["tick"],geometry,piece)
        disp,full=piece["displacement"],piece["capacity"]
        assert 0<=disp<=full+.00001
        force=piece["buoyancy"]
        assert max(abs(v) for v in (force[0],force[2]))<1e-7
        assert abs(force[1]-9.81*piece["density"]*disp)<.06,(snap["tick"],piece)
        if active:
            assert abs(full-b["publication"][id]["fit"]["volume"])<.00002
            measured[id]=piece
        else:
            assert not full and not disp
            assert all(piece[k]==[0.,0.,0.]for k in ("center","buoyancy","dragForce","moment"))
    assert seen==b["slots"]
    if mode!="none":
        assert abs(sum(v["capacity"]for v in measured.values())-snap["maximum"])<.00002
    return measured
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--mode",nargs="+",choices=["exact","column","none"],default=["exact","column","none"])
    args=parser.parse_args()
    for scenario in args.mode:
        folder=args.out/scenario if args.out else None
        with gb.sandbox() as p:trial(p,folder,scenario)
