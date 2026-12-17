"""A body-free cosmetic emitter, regional retirement and a sound-ready cursor."""
from game import *
from bind import debris_only
from solid import tag
import argparse
import math

GAME="""
function step(f){
 const {target,revision}=collection
 const x=f.extension("destruction"),d=x.methods,s=f.state,t=f.tick
 const m=MATERIAL
 if(t===3){
   for(let i=0;i<3;i++)d.cue("spark"+i,{target,revision,request:i+1,
      point:[i-1,.92+i*.35,0],part:200+i,material:m,cause:101+i,water:i===2})
 }
 if(t===4){
   s.predictions=[]
   for(let sequence=1;sequence<=3;sequence++){
     const p=d.landings({target,sequence}),e=d.event({target,sequence})
     s.predictions.push({sequence,source:p.source,admitted:p.admitted,count:p.count,
       offsets:p.offsetSamples.slice(0,2),points:p.points.slice(0,2),
       matches:p.source===e.id&&e.cosmetic&&p.cosmetic,eventKind:e.kind})
   }
 }
 if(t===6||t===7)d.retire("remove"+t,{target,revision,request:4,through:3,
     shape:2,point:[-1,.92,0],extent:[.25,.25,.25]})
 if(t===8)d.retire("conflict",{target,revision,request:4,through:3,shape:2,
     point:[0,.92,0],extent:[.25,.25,.25]})
 for(const [k,v] of Object.entries(f.results))s[k]=v
 const notices=destructionEffects(f,x,target,s.cursor)
 for(const row of notices)s.heard.push({...row,delivered:t})
 s.info=d.bursts({target})
 return {}
}
return {step}
"""


def run_test(folder):
    asset,_=prepare(dict(id="dust",material="ceramic",source=dict(kind="box",size=[1,1,1])))
    cfg=debris_only(asset,capacity=42,cues=2,palette=dict(ceramic=dict(count=16)),
          physics=[.086,12,9.81,.27],launch=[.1,1.2,.1,.7],cleanup=[4.,.38,2.3,2],wind=0)
    assert not cfg["actors"] and cfg["slots"]==0
    state=dict(cursor={},heard=[])
    with gb.sandbox() as p:
        rev=world(p,cfg,GAME.replace("MATERIAL",str(tag("ceramic"))),state=state,
            functions=(AUTHOR/"effects.psy").read_text(),options=dict(eye=[1.5,1.36,3.6],focus=[0,.8,0]),
            terrain=dict(form="flat",water="dry",turf="#61605c"))
        run=start(p,rev,folder)
        t=0
        rows={}
        for end in [1,3,4,5,6,7,10,16,26,36,40,43,45,49,53,57,60,65,70,80,99,132,146,180]:
            row=step(p,run,t,end)
            t=end
            if end==10:
                snap=p.call("run.snapshot",run=run,expectedTick=t,requestKey="before-events")["snapshot"]
            if end in (1,10,70,180):assert not bodies(p,run)
            rows[t]=row
        s=rows[180]["state"]
        pred=s["predictions"]
        assert [x["admitted"] for x in pred]==[10,16,16]
        assert [x["eventKind"] for x in pred]==[12,12,11]
        assert all(x["matches"] and x["count"]==2 for x in pred)
        assert s["remove6"]==s["remove7"] and s["remove6"]["affected"]==1
        assert s["conflict"]["code"]==3
        assert s["cursor"]["missed"]==0 and s["cursor"]["suppressed"]==2
        assert [rows[k]["state"]["info"]["allocated"] for k in (4,7,180)]==[42,32,0]
        assert rows[4]["state"]["info"]["dropped"]==6
        assert s["info"]["cleaned"]==1 and s["info"]["expired"]==2
        assert len(s["heard"])==4 and len(set(x["key"] for x in s["heard"]))==4,s["heard"]
        for cue in s["heard"]:
            assert cue["cosmetic"] and cue["sequence"] in (2,3)
            expected=pred[cue["sequence"]-1]
            assert cue["sample"]==3*800+expected["offsets"][cue["lane"]]
            assert cue["delivered"]==1+math.ceil(cue["sample"]/800)
            assert math.dist(cue["point"],expected["points"][cue["lane"]])<1e-5
        p.call("run.restore",run=run,expectedTick=t,snapshot=snap,requestKey="seek")
        t=10
        for end in [40,60,80,180]:
            row=step(p,run,t,end,key="retry")
            t=end
            assert row["digest"]==rows[t]["digest"] and row["state"]["heard"]==rows[t]["state"]["heard"]
        stop(p,run,t)
        if folder:
            route(p,folder,rev,list(rows.values()),dict(ids=[],captures=[4,7,26,43,53,99,146]))
        print("Prediction at 48 kHz",[(x["sequence"],x["lane"],x["sample"]) for x in s["heard"]])
        return rows


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    opt=parser.parse_args()
    run_test(opt.out)
