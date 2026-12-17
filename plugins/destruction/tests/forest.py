"""A real Vegetation plot, one prepared standing tree and two world cells."""
from game import *
import argparse
from bind import rotate
from bridge import block,join
from solid import sub

VEGETATION=ROOT.parent/"vegetation"
GRID=dict(size=16,origins=dict(wood=[0,0,0],marsh=[1,0,0]))

def tree():
    regions=[block("stump",[0,.21,0],[.39,.42,.39]),
             block("trunk",[0,1.98,0],[.31,3.12,.31]),
             block("east",[.608,2.38,0],[.905,.148,.14]),
             block("west",[-.55,2.98,0],[.79,.14,.14])]
    recipe=dict(id="timber",material="wood",regions=regions,anchors=[dict(group="stump")],
                clusters=[dict(id="crown",members=["trunk","east","west"])],
                joins=[dict(id="base",first="stump",second="trunk",centre=[0,.42,0],
                            normal=[0,1,0],area=.0961),
                       dict(join("fork","trunk","east",.155,2.38),area=.0196),
                       dict(join("limb","trunk","west",-.155,2.98),area=.0196)])
    asset,_=prepare(recipe)
    b=binding(asset,pool=[["crown"],["trunk","west"],["trunk"],["east"],["west"]],
              holder_ids=dict(stump="root",trunk="standing",east="fork",west="limb"),
              release_ids={13:"falling",1:"branch1",12:"beam",4:"log",8:"branch2"},
              mask=1,body=dict(terrain=False),
              effects=dict(floor=0,launch=[.2,1.,0,1.1]))
    assert b["keys"]==["east","stump","trunk","west"]
    styles={}
    for actor,pub in b["publication"].items():
        parts=[]
        x,y,z,w=pub["rotation"]
        inverse=[-x,-y,-z,w]
        def add(kind,p,size,c):
            parts.append(dict(kind=kind,size=size,translation=rotate(inverse,sub(p,pub["pivot"])),
                              rotation=inverse,color=c))
        for region in regions:
            k=region["id"]
            if k not in pub["parts"]:continue
            src=region["source"]
            add("box",src["centre"],src["size"],"#855334")
            if k in ("east","west"):
                side=1 if k=="east" else -1
                y=src["centre"][1]
                for dx,dy,dz,size,color in [(.9,.31,0,1.04,"#4f6e34"),
                     (.69,.5,.26,.83,"#719041"),(1.12,.59,-.09,.65,"#95a543")]:
                    add("sphere",[dx*side,y+dy,dz],[size,.85*size,.94*size],color)
        styles[actor]=dict(kind="group",parts=parts)
    return b,styles

def extras(b):
    shared=[*b["actors"],"timber"]
    cells=dict(GRID,focus="timber",collision=dict(tags=["floor"],margin=2,limit=2))
    levels=dict(version=1,initial="wood",shared=["camera",*shared],leadTicks=2,
                references=["oak","reed",*shared],cells=cells,
                scenes=dict(wood=dict(roots=["deck","oak"]),marsh=dict(roots=["reed"])))
    return """
entity("oak",[0,0,0],{Driver:{}})
entity("reed",[-8,0,1],{Driver:{}})
ops.push({op:"create",id:"deck",tags:["floor"],at:[0,-.25,0],components:{
 Body:{kind:"static",shape:{type:"box",halfExtents:[7.5,.25,6]}},
 Visual:{kind:"box",size:[15,.5,12],color:"#777042"}}})
ops.push({op:"level.configure",value:LEVELS})
""".replace("LEVELS",json.dumps(levels))
GAME="""
function step(f){
 const x=f.extension("destruction"),d=x.methods,v=f.extension("vegetation").methods
 const s=f.state,t=f.tick,actors={},out={actors}
 const cfg=destructionRebase(f,collection,x,grid,s.cursor)
 const {target,revision,groups,bonds}=cfg
 const swap=destructionStep(f,cfg,actors,x)
 const change=destructionChanges(cfg,swap,t)
 if(change.bodies.length)s.changes.push(change)
 s.packet=destructionRetirePlant(plantFields,v,change,{
      id:"oak",event:8101,stable:8013,trunk:groups.trunk,
      transform:{translation:cfg.rest,rotation:cfg.rotation,scale:[1,1,1]},
      parts:["stump","trunk","east","west"]
    },s.packet)
 if(s.packet?.tick===t){
   d.impulse("gust",{target,revision,group:groups.trunk,point:[0,3.34,0],
        vector:[170,1,-8],request:2})
 }
 if(s.packet?.tick===t-1)s.receipt=destructionPlantReceipt(s.packet,f.results.felloak)
 if(t===1)v.calendar("climate",{day:137,interval:2,days:1})
 if(t===7)d.detach("split",{target,revision,bond:bonds.base,request:1,cause:117})
 if(t===16)d.detach("fork",{target,revision,bond:bonds.fork,request:3,cause:118})
 if(t===21)d.detach("branch",{target,revision,bond:bonds.limb,request:4,cause:119})
 for(const key of ["split","fork","gust","branch","retireAgain"])
    if(f.results[key])s.ack[key]=f.results[key]
 if(t===46||t===79){
    out.level={to:f.level.id==="wood"?"marsh":"wood",leadTicks:2,
      carry:{entities:destructionRoster(cfg),camera:true,rebase:true,
          state:["cursor","packet","receipt","changes","ack"],
          extensions:["destruction","vegetation"]}}
 }
 if(t===87)v.remove("retireAgain",{plot:"oak",event:s.packet.event})
 s.live=f.level.id
 s.status=f.level.refs.oak.status
 if(t>1&&f.level.entered!==t){
    s.current=v.phenotype({plot:f.level.id==="wood"?"oak":"reed"})
    s.retired=v.progress({}).removed
    s.blockers=f.scene({type:"ray",origin:[cfg.rest[0],1.6,-3],direction:[0,0,1],
                            distance:6,filter:{terrain:false}}).map(r=>r.id)
 }
 return out
}
return {step}
"""

def check(p,out):
    b,styles=tree()
    functions="const grid="+json.dumps(dict(GRID,home="wood"))+"\n"
    for file in [VEGETATION/"runtime/fields.psy",AUTHOR/"cells.psy",AUTHOR/"transfers.psy"]:
        functions+=file.read_text()+"\n"
    mounts=[dict(op="component.set",entity=name,component="Extensions",
                 value=dict(vegetation=dict(Plot=dict(stable=stable,initial=.88,guild=guild))))
            for name,stable,guild in [("oak",8013,1),("reed",8014,4)]]
    rev=world(p,b,GAME,names=["vegetation"],visuals=styles,functions=functions,extras=extras(b),
              state=dict(cursor={},packet=None,receipt=None,ack={},changes=[]),bindings=mounts,
              options=dict(eye=[4,2.5,7],focus=[1,1.75,0],fov=43))
    run=start(p,rev,out)
    rows={}
    t=0
    for end in [3,7,8,9,16,17,21,22,33,47,48,49,66,80,81,82,87,88,115,175]:
        row=step(p,run,t,end)
        t=end
        owners=verify_owners(b,bodies(p,run))
        row["owners"]=owners
        s=row["state"]
        print(t,s["live"],s["status"],s.get("retired"),owners,s.get("blockers"),flush=True)
        rows[t]=row
        if t==7:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="pending")["snapshot"]
    assert rows[7]["state"]["blockers"]==["standing"]
    assert set(rows[8]["owners"])=={"falling","root"}
    assert set(rows[17]["owners"])=={"branch1","beam","root"}
    for t0 in (22,47,48,49,80,81,82,175):
        assert set(rows[t0]["owners"])=={"branch1","branch2","log","root"}
    assert not rows[175]["state"]["blockers"]
    assert rows[49]["state"]["current"]["stable"]==8014 and rows[49]["state"]["status"]=="unloaded"
    assert rows[82]["state"]["current"]["removed"] and rows[82]["state"]["status"]=="loaded"
    assert s["retired"]==1 and s["receipt"]["effectiveTick"]==8
    assert s["current"]["stable"]==8013 and s["current"]["event"]==8101 and not s["current"]["species"]
    assert len(s["changes"])==3 and [r["released"] for r in s["changes"]]==[13,0,0]
    assert s["ack"]["retireAgain"]==s["receipt"] and all(r["accepted"] for r in s["ack"].values())
    p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
    t=7
    for end in [9,17,49,82,88,175]:
        assert step(p,run,t,end,key="again")["digest"]==rows[end]["digest"]
        t=end
    stop(p,run,t)
    if out:route(p,out,rev,list(rows.values()),dict(ids=list(b["actors"]),captures=[7,9,17,33,66,175]))
    print("Tree retirement and replay passed",s["receipt"])

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    with gb.sandbox() as p:check(p,args.out)
