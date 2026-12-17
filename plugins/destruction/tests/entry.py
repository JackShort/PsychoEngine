"""Water entry, single-source flotation and local weather on released timber."""
from game import *
from solid import tag
import argparse
import math


GAME="""
function step(f){
 const x=f.extension("destruction"),d=x.methods,t=f.tick,s=f.state
 const air=installed.atmosphere&&f.extension("atmosphere").methods
 const ocean=installed.ocean&&f.extension("ocean").methods
 const {target,revision,groups}=collection,actors={}
 const swap=destructionStep(f,collection,actors,x)
 if(t===1){
    if(ocean)ocean.configure("sea",{level:0,wind:[2,-2],weather:0,
        current:[.05,.18],fetch:1100,swellA:[1,0,.046,12],swellB:[0,1,.018,8],
        seed:12,sources:511,foamLife:1})
    if(air){
        air.configure("coast",{seed:73,center:[0,40,0],span:[800,240,600]})
        air.setRegion("wind",{id:0,mask:4,wind:[4,0,-3]})
    }
 }
 if(air&&t===11)air.setRegion("turn",{id:0,mask:4,wind:[-2,0,6]})
 const current=air&&air.sample({point:[0,1,0]})
 if(t>=2&&air&&!destructionAirflow(f,x,collection,current))throw Error("missing flow")
 if(t===5){
    s.air=current?.wind||[0,0,0]
    d.cue("dust",{target,revision,request:1,material:WOOD,point:[-1.3,1.,0],cause:1})
 }
 if(t===8)d.detach("break",{target,revision,request:1,group:groups.plank,cause:6})
 if(t>5){
    const rows=d.landings({target,sequence:1,wind:0})
    s.dust={id:rows.source,drift:rows.drift,sample:rows.offsetSamples[0],point:rows.points[0]}
 }
 const hits=destructionWaterEntries(f,x,collection,swap,s.cursor,{speed:.4,hysteresis:.12})
 for(const h of hits){
   const receipt=destructionSplash(x,ocean,h,s.entries.length+2,{cause:17})
   s.entries.push({h,receipt,wind:current?.wind||[0,0,0]})
 }
 for(const [key,value] of Object.entries(f.results))if(value&&"accepted" in value)s.receipts[key]=value
 if(ocean){
    const q=ocean.status({})
    s.impulses=q.impulses
    s.hulls=q.hulls
 }
 if(t>1){
    const active=swap.now[0]
    const centre=f.actors[active].translation
    const w=f.scene({type:"water",point:centre})
    s.free=active==="floating"
    s.height=centre[1];s.level=w?.height??null;s.water=w?.id??null
    s.v=f.actors[active].velocity
    if(ocean&&w){
       const same=ocean.surface({point:centre})
       if(!same.wet||Math.abs(same.height-w.height)>.00001)throw Error("provider mismatch")
    }
 }
 const n=d.bursts({target}).sequence
 for(let k=s.last+1;k<=n;k++){
    const e=d.event({target,sequence:k})
    if(e.kind===11){
       const r=d.landings({target,sequence:k,wind:0})
       s.spray.push({id:r.source,seq:k,point:e.point,tick:e.tick,droplets:r.admitted,
                    splash:r.splash,drift:r.drift,sounds:r.count})
    }
 }
 s.last=n
 return {actors}
}
return {step}
"""

def setup(p,water,wind,lift):
    asset,_=prepare(dict(id="beam",material="wood",
              regions=[dict(id="plank",source=dict(kind="box",size=[1.8,.4,.8],material="timber"))],
              anchors=[dict(group="plank")]))
    b=binding(asset,rest=[0,1.48,0],mask=1,body=dict(buoyancy=lift,terrain=True,canSleep=False),
              effects=dict(floor=0,wind=.25,cues=3,splash=True),release_ids={1:"floating"})
    for v in b["actors"].values():v["at"]=[v["at"][0],v["at"][1]+3,v["at"][2]]
    terrain=dict(form="flat",water="sea",elevation=-3,hydrology=dict(bodies=[
         dict(id="bay",kind="ocean",height=0,flow=[.05,.18],drag=2.7)]))
    code=GAME.replace("WOOD",str(tag("wood")))
    names=(["ocean"] if water else [])+(["atmosphere"] if wind else [])
    print(names,lift,flush=True)
    rev=world(p,b,code,names=names,functions=(AUTHOR/"environment.psy").read_text(),
             state=dict(entries=[],spray=[],receipts={},cursor={},last=0),
             terrain=terrain,options=dict(eye=[2.4,1.6,4],focus=[0,.71,0],fov=36))
    return b,rev

def check(p,folder,water=True,wind=True,lift=2.1):
    b,rev=setup(p,water,wind,lift)
    run=start(p,rev,folder)
    rows={}
    t=0
    for end in [2,6,8,9,12,20,26,31,35,37,39,41,43,45,48,51,54,59,65,78,93,119,140,177,201]:
        row=step(p,run,t,end)
        t=end
        s=row["state"]
        row["owners"]=verify_owners(b,bodies(p,run))
        if t in (2,9,26,39,43,54,78,140,201):print(t,s["water"],s["height"],s["level"],
                       len(s["entries"]),s.get("impulses"),flush=True)
        if t==31:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="drop")["snapshot"]
        rows[t]=row
    print("Water",[(e["h"]["tick"],e["h"]["speed"]) for e in s["entries"]],"wind",s["dust"]["drift"],flush=True)
    assert all(r["accepted"] for r in s["receipts"].values())
    assert len(s["entries"])==len(s["spray"])==(2 if lift else 1)
    assert s["water"]==("ocean" if water else "bay")
    assert all(not row["state"].get("hulls") for row in rows.values())
    assert s["dust"]==rows[6]["state"]["dust"]
    assert math.dist(s["dust"]["drift"],[v*.25 for v in s["air"]])<1e-6
    for entry,drop in zip(s["entries"],s["spray"]):
        hit=entry["h"]
        msg=entry["receipt"]
        assert hit["owner"]=="floating" and hit["speed"]>.4
        assert math.dist(hit["point"],drop["point"])<1.e-5
        assert drop["splash"] and drop["tick"]==hit["tick"]+1
        assert drop["droplets"]>0 and not drop["sounds"]
        assert math.dist(drop["drift"],[v*.25 for v in entry["wind"]])<1.e-5
        assert msg["ripple"]==water and s["receipts"][msg["key"]]["accepted"]
        if water:assert s["receipts"][msg["key"]+"Ripple"]["accepted"]
    assert abs(s["level"]-s["height"])<.2 if lift else s["height"]< -2.5
    if water:
        assert rows[43]["state"]["impulses"]==1 and rows[78]["state"]["impulses"]==0
        assert rows[39]["state"]["entries"][0]["h"]["tick"]==38
    p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
    t=31
    for end in [39,43,59,78,119,201]:
        assert step(p,run,t,end,key="again")["digest"]==rows[end]["digest"]
        t=end
    stop(p,run,t)
    if folder:route(p,folder,rev,list(rows.values()),dict(ids=list(b["actors"]),
                    captures=[6,26,39,43,51,65,119,201]))
    return s
def compare(a,b,c):
    assert a["dust"]["sample"]==b["dust"]["sample"]
    seconds=a["dust"]["sample"]/48000.
    offset=[v*.5*seconds**2 for v in a["dust"]["drift"]]
    measured=[x-y for x,y in zip(a["dust"]["point"],b["dust"]["point"])]
    assert math.dist(offset,measured)<.0001,(offset,measured)
    assert a["entries"][0]["h"]["tick"]==c["entries"][0]["h"]["tick"]
    assert c["height"]+2.5<a["height"]
    return dict(acceleration=a["dust"]["drift"],expected=offset,actual=measured,
                lift=a["height"]-c["height"],committedTick=a["entries"][0]["h"]["tick"],
                speed=a["entries"][0]["h"]["speed"])


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    proof=[]
    for tagname,water,wind,lift in [("coast",True,True,2.1),("builtin",False,False,2.1),("weight",True,True,0.)]:
        with gb.sandbox() as p:
            proof.append(check(p,args.out/tagname if args.out else None,water,wind,lift))
    verdict=compare(*proof)
    print("Single-source flotation and retained wind passed",verdict)
    if args.out:gb.write(args.out/"control.json",verdict)
