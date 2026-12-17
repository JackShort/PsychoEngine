"""A solved character reacts to support loss while its crowd follows committed geometry."""
from game import *
import runpy
import argparse

MOTION=ROOT.parent/"character-animation"
BUDGETS={"character-animation":dict(systemFuel=dict(prePhysics=200000,animation=900000,postPhysics=120000)),
         "crowds":dict(systemFuel=dict(prePhysics=890000,postPhysics=900000))}


def actor(p,rev):
    job=runpy.run_path(str(MOTION/"tests/fixture.py"))["character"]()
    p.rev=p.call("models.prepare",base=rev,requestKey="courier",**job)["revision"]
    profile=json.loads((MOTION/"profiles/guide.json").read_text())
    feed,_=runpy.run_path(str(MOTION/"author/bind.py"))["bind"](
            p,job["id"],profile,"courier",feed=True,stage="afterIK")
    attachments={"character-animation":dict(Rig=profile["rig"],PoseInput=feed,
                  Posture=dict(rig="courier",plantMask=3)),
                 "crowds":dict(Member=dict(id=1,group=1))}
    visual=dict(kind="model",asset=job["id"],clip="pause",translation=[0,-.9,0])
    body=dict(kind="kinematic",shape=dict(type="capsule",radius=.2,halfHeight=.7))
    components=dict(Driver={},Visual=visual,Body=body,Transform=dict(rotation=[0,.70710678,0,.70710678]),Extensions=attachments)
    op=dict(op="create",id="courier",at=[-2.25,.9,.25],components=components)
    return p.call("scene.patch",base=p.rev,ops=[op],requestKey="place-character")["revision"]

EXTRAS="""
ops.push({op:"navigation.configure",value:{
   bounds:[-4,-.5,4,1],cell:.5,profiles:{walk:{radius:.2,height:1.8}},
   links:[{id:"door",kind:"door",body:"pinned",width:1.2,
           from:[-.75,0,.25],to:[.75,0,.25],extraCost:.25}]
}})
for(const edge of [-.46,.96])for(let i=0;i<16;i++){
 shape("stone"+(edge>0?"a":"b")+i,[i*.46-3.45,.015,edge],
       {kind:"box",size:[.422,.03,.056],color:"#dcb276",bevel:.009})
}
"""

GAME="""
function step(f){
 const t=f.tick,s=f.state,x=f.extension("destruction"),a=f.extension("character-animation")
 const actors={},e=f.extension("crowds"),m=e.methods
 const {target,revision,groups}=collection
 const swap=destructionStep(f,collection,actors,x)
 const passage=destructionPassage(f,collection,swap,{
    group:groups.slab,membersOnly:true,
    route:{type:"route",actor:"courier",profile:"walk",to:[2.25,0,.25],budget:64},
    ray:{type:"ray",origin:[-.75,.55,.25],direction:[1,0,0],distance:1.5,
         filter:{terrain:false,layer:1,mask:16}}
 },s.cursor)
 s.passage=passage
 if(passage.initial||passage.changed||passage.lost||passage.restored)
    s.changes.push(passage)
 const refresh=()=>e.request("map"+t,"surface",{index:0,ignore:"courier"})
 if(t===1){
    const profile=2686853648
    refresh()
    e.request("configure","configure",{group:1,profile,limits:[1.85,6,6,.08]})
    e.request("plan","flowField",{field:1,goal:29,profile,radius:.2,budget:24})
    e.request("trip","move",{group:1,field:1,destination:[2.25,.9,.25]})
 }
 if(t===20)x.methods.detach("lose",{target,revision,request:1,group:groups.slab,cause:71})
 if(passage.lost){
   a.methods.reach("react",{actor:"courier",id:1,slot:2,space:1,relativeTo:null,
       point:[.39,1.235,.46],orientation:[0,0,0,1],weight:1,priority:55,
       tolerance:.015,fadeTicks:7,releaseTicks:8})
   x.methods.impulse("slide",{target,revision,request:2,group:groups.slab,
       point:[0,.86,.25],vector:[0,0,IMPULSE]})
 }
 if(passage.opened&&!s.cleared){
   refresh()
   s.cleared=t
   a.methods.release("relax",{actor:"courier",id:1,fadeTicks:9})
 }
 for(const [k,r] of Object.entries(f.results)){
    if("accepted" in r&&!r.accepted)throw Error("Failed "+k+" code "+r.code)
    if(k==="react"||k==="relax")s[k]=r
 }
 const hero=f.actors.courier
 s.hero=hero.translation
 const velocity=hero.movement?.displacement||[0,0,0]
 const walk=Math.hypot(velocity[0],velocity[2])>.001
 // Planted feet belong to the stationary phase, including the reach.
 // Let the authored gait move both legs until the controller stops.
 const posture=a.read("courier","Posture")
 const stance=walk?0:3
 if(posture.plantMask!==stance)a.write("courier","Posture",{plantMask:stance})
 actors.courier={clip:walk?"stride":"pause",animation:{fade:.12}}
 s.clip=hero.clip
 if(!s.cleared&&s.hero[0]>-.4)throw Error("Entered unopened passage")
 s.slab=f.actors.slider.translation
 s.writes=a.read("courier","PoseInput").written
 s.holds=posture.active
 s.stance=posture.plantMask
 if(t>1){
    const q=m.trace({id:1}),map=m.surfaceInfo({}),field=m.planner({field:1})
    s.member={cell:q.cell,status:q.status,next:q.next,position:q.position}
    s.map={cells:map.cells,blocked:map.blocked,revision:map.revision,invalidations:field.invalidations}
 }
 return {actors}
}
return {step}
"""

def scene(p):
    a,_=prepare(dict(id="threshold",material="wood",
       regions=[dict(id="slab",source=dict(kind="box",material="oak",size=[.27,1.7,1.44]))],
       properties=dict(friction=.5,restitution=0.),anchors=[dict(group="slab")]))
    b=binding(a,rest=[0,.95,.25],holder_ids=dict(slab="pinned"),release_ids={1:"slider"},
              body=dict(lockRotation=True),effects=dict(floor=0))
    script=GAME.replace("IMPULSE",str(4.6*b["actors"]["slider"]["body"]["mass"]))
    helpers=(AUTHOR/"transfers.psy").read_text()
    trim="#d89632"
    face=[dict(kind="box",size=[.22,1.7,1.44],color="#254257",bevel=.024)]
    for sign in [-1,1]:
        for i in range(5):
            face.append(dict(kind="box",size=[.026,1.32,.251],color="#52777d",
                             translation=[.116*sign,0,.265*(i-2)],bevel=.007))
        for y in [-.75,.75]:
            face.append(dict(kind="box",size=[.035,.133,1.4],translation=[.118*sign,y,0],
                             color=trim,bevel=.009))
    for z in [-.7,.7]:
        face.append(dict(kind="box",size=[.26,1.68,.039],color=trim,translation=[0,0,z]))
    styles=dict.fromkeys(b["actors"],dict(kind="group",parts=face))
    rev=world(p,b,script,extras=EXTRAS,visuals=styles,names=["crowds","character-animation"],budgets=BUDGETS,
              terrain=dict(form="flat",water="dry",turf="#726650"),functions=helpers,
              state=dict(cursor={},changes=[],cleared=0),
              options=dict(eye=[2.35,3.3,-6.7],focus=[0,.86,.44],fov=36))
    return b,actor(p,rev)


def check(p,folder=None):
    b,rev=scene(p)
    run=start(p,rev,folder)
    rows={}
    t=0
    for end in [2,12,20,21,22,28,31,34,38,44,52,76,96,117,146,178,206,238]:
        row=step(p,run,t,end)
        t=end
        s=row["state"]
        row["owners"]=verify_owners(b,bodies(p,run))
        m=s["map"]
        print(t,s["passage"]["route"],s["passage"]["blockers"],s["cleared"],s["writes"],
              s["holds"],round(s["hero"][0],3),m["blocked"],m["invalidations"],s["member"]["status"],flush=True)
        rows[t]=row
        if t==22:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="lost")["snapshot"]
    print(s["changes"],s.get("react"),s.get("relax"),s["map"],flush=True)
    assert len(s["changes"])==3
    before,change,after=s["changes"]
    assert before["route"]=="blocked" and before["blockers"]==["pinned"]
    assert change["lost"]==1 and change["effective"]==21
    assert rows[22]["state"]["passage"]["blockers"]==["slider"]
    assert not rows[31]["state"]["passage"]["ready"] and not rows[31]["state"]["passage"]["blockers"]
    assert after["opened"] and after["observed"]==34 and s["cleared"]==35
    assert all(r["state"]["writes"]==16 for r in rows.values())
    assert rows[20]["state"]["holds"]==3 and rows[28]["state"]["holds"]==7 and s["holds"]==3
    assert all(r["state"]["hero"][0]<-2.24 for k,r in rows.items() if k<=34)
    assert s["map"]["invalidations"]==1 and rows[44]["state"]["map"]["blocked"]<rows[28]["state"]["map"]["blocked"]
    assert s["hero"][0]>2.17 and s["member"]["status"]==2
    assert rows[96]["state"]["clip"]=="stride"
    assert all(rows[t]["state"]["holds"]==rows[t]["state"]["stance"]==0 for t in (76,96,117,146))
    assert rows[238]["state"]["stance"]==3
    p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
    t=22
    for end in [34,38,76,146,238]:
        assert step(p,run,t,end,key="again")["digest"]==rows[end]["digest"]
        t=end
    stop(p,run,t)
    if folder:route(p,folder,rev,list(rows.values()),dict(ids=list(b["actors"]),
                   captures=[12,28,34,44,96,146,238]))
    print("Support cue, passage validation and controller replay passed",flush=True)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    with gb.sandbox() as p:check(p,args.out)
