"""Inspect sun and lamp contributions to real chips on both profiles."""
from game import *
from bind import debris_only
from solid import tag
import argparse

CODE="""
function step(f) {
 const s=f.state,x=f.extension("destruction"),d=x.methods
 const {target,revision}=collection
 if(f.tick===3){
   for(let i=0;i<12;i++){
      d.cue("launch"+i,{target,revision,request:i+1,material:CERAMIC,cause:i+1,
             point:[((i%4)-1.5)*.47,1.55+(Math.floor(i/4)-1)*.41,0]})
   }
 }
 if(f.tick===4){
   for(const r of Object.values(f.results))if(!r.accepted)s.issues++
 }
 s.items=d.bursts({target}).allocated
 // This roof stays above the lens. Only its shadow can land on the chips.
 return {actors:{roof:{translation:[f.tick===9?0:21,4,0]}}}
}
return {step}
"""
SETUP="""
shape("roof",[21,4,0],{kind:"box",size:[10,.2,8],gi:false,color:"#171629"},{Driver:{}})
"""

def exercise(out):
    asset,_=prepare(dict(id="fragments",material="ceramic",source=dict(kind="box",size=[1,1,1])))
    cfg=debris_only(asset,capacity=96,cues=1,
        palette=dict(ceramic=dict(count=4,color=[.44,.40,.36],finish=[.39,.12,.0,.16])),
        physics=[.112,.0,.01,0.],launch=[0.,0.,0.,0.],cleanup=[4.,.38,2.3,1],wind=0)
    with gb.sandbox() as p:
        settings=dict(eye=[0,1.55,3.],focus=[0,1.55,0],fov=29,
            environment=dict(sun=[.17,.87,.47],sunStrength=3.,fog=0,sky=dict(brightness=.03,ambient=.2),
                             clouds=0,rain=0,wind=0,vegetation=0))
        rev=world(p,cfg,CODE.replace("CERAMIC",str(tag("ceramic"))),options=settings,extras=SETUP)
        run=start(p,rev,out)
        t=0
        rows=[]
        for at in (1,4,8,9,10):
            row=step(p,run,t,at)
            t=at
            if t>=4:assert row["state"]["items"]==48 and not row["state"]["issues"],row
            rows.append(row)
        stop(p,run,t)
        route(p,out,rev,rows,dict(captures=[8,9,10]))

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path,required=True)
    exercise(parser.parse_args().out)
