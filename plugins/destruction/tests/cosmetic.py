"""Replay identical gameplay with full, compact and suppressed chip counts."""
from game import *
from solid import tag
import argparse

GAME="""
function step(f) {
 const actors={},s=f.state,x=f.extension("destruction"),d=x.methods
 const {target,revision}=collection
 destructionStep(f,collection,actors,x)
 const info=d.inspect({target})
 if(f.tick===7)d.detach("cut",{target,revision,request:1,group:2,cause:42})
 if(f.tick===8) {
   for(let j=0;j<32;j++){
     const point=[-.98+(j%8)*.28,.72+Math.floor(j/8)*.34,.24]
     d.cue("spark"+j,{target,revision,request:j+1,material:MATERIAL,point,cause:903})
   }
 }
 if(f.tick===9) for(let j=0;j<32;j++){
   if(!f.results["spark"+j]?.accepted)s.issues++
 }
 s.sequence=info.sequence
 s.landings=info.landings
 s.sleep=info.sleeping
 s.physical=info.active
 if(f.tick===12)s.trigger=d.event({target,sequence:3})
 return {actors}
}
return {step}
"""

def exercise(folder):
    b=panel("brick",effects=dict(capacity=800,cues=2,
        palette=dict(brick=dict(count=32,color=[.58,.24,.08])),
        physics=[.056,10.,9.81,.34],launch=[.1,1.7,.5,2.3],
        cleanup=[4.5,.28,2.8,1]))
    with gb.sandbox() as p:
        rev=world(p,b,GAME.replace("MATERIAL",str(tag("brick"))),
            terrain=dict(form="flat",water="dry",turf="#656963"),
            options=dict(eye=[2.4,2.6,4.7],focus=[0,1,.15]))
        run=start(p,rev,folder)
        t=0
        rows=[]
        for tick in [1,6,7,8,9,12,23,35,55,73,95,125,166,196,221,245]:
            row=step(p,run,t,tick)
            t=tick
            observed=bodies(p,run)
            row["owners"]=verify_owners(b,observed)
            row["ray"]=p.call("physics.query",run=run,query=dict(type="ray",
                origin=[.5,1.2,2],direction=[0,0,-1],distance=4))["hits"]
            assert len(row["ray"])<=1
            assert row["state"]["issues"]==0
            rows.append(row)
        stop(p,run,t)
        s=row["state"]
        assert s["trigger"]["cosmetic"] and s["trigger"]["kind"]==12
        assert s["physical"]==1 and s["landings"]==1 and s["sleep"]==1
        assert rows[2]["ray"][0]["id"]=="panel.pin1" and rows[3]["ray"][0]["id"]=="panel.piece2"
        print("Retained one physical obstacle through",s["sequence"],"events")
        if folder:
            route(p,folder,rev,rows,dict(ids=list(b["actors"]),captures=[6,9,12,23,55,95,166,221]))
        return rows


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--out",type=Path)
    exercise(parser.parse_args().out)
