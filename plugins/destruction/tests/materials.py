"""Normalized response, field selection, retained damage and retry semantics."""
from game import *
from bonds import PRESETS
import math
import argparse

CODE="""
function step(f){
 const {target,revision}=collection
 const bond=Object.values(collection.bonds)[0]
 const x=f.extension("destruction"),d=x.methods,s=f.state,t=f.tick,actors={}
 destructionStep(f,collection,actors,x)
 const view=d.connection({target,bond})
 if(t===1){
   const weights=[]
   for(const spec of [{shape:1},{shape:2},{shape:3},{shape:4},{shape:1,world:true}]){
      const pick=d.select({target,bond,falloff:1,...spec,
        point:[.25,spec.world?1.2:0,0],extent:spec.shape===3?[.5,0,0]:[.5,.5,.5]})
      weights.push(pick.weights[0])
   }
   s.weights=weights
 }
 if(t===3||t===8) d.apply("strike",{target,revision,request:t,bond,amount:DOSE,mode:MODE,cause:t+10})
 if(t===4)d.apply("retry",{target,revision,request:3,bond,amount:DOSE,mode:MODE,cause:13})
 if(t===6)d.detach("invalid",{target,revision:revision-1,request:6,bond})
 if(t===11)d.detach("stale",{target,revision,request:2,bond})
 if(f.results.strike)s.responses.push(f.results.strike)
 for(const k of ["retry","invalid","stale"])if(f.results[k])s[k]=f.results[k]
 s.link=view
 s.status=d.inspect({target})
 s.events=s.events||[]
 while(s.events.length<s.status.sequence&&s.events.length<20)
    s.events.push(d.event({target,sequence:s.events.length+1}))
 return {actors}
}
return {step}
"""
def check(material,mode):
    b=panel(material)
    dose=.115 if mode==0 else .25
    with gb.sandbox() as p:
        program=CODE.replace("DOSE",str(dose)).replace("MODE",str(mode))
        rev=world(p,b,program,state=dict(responses=[]),options=dict(play=dict(physics=dict(gravity=[0,0,0]))))
        run=start(p,rev)
        rows={}
        t=0
        for tick in [1,4,5,7,9,10,12]:
            row=step(p,run,t,tick)
            t=tick
            if t==5:
                snapshot=p.call("run.snapshot",run=run,expectedTick=t,requestKey="impact")["snapshot"]
            rows[t]=row
        s=rows[12]["state"]
        assert math.dist(s["weights"],[.5,.5,.5,.75,.5])<1e-5
        assert s["retry"]==s["responses"][0]
        assert s["invalid"]["code"]==2 and s["stale"]["code"]==3
        assert rows[4]["state"]["link"]["retained"]==rows[5]["state"]["link"]["retained"]
        profile=PRESETS[material]
        threshold=profile["resistance"]*math.sqrt(.4)
        first=rows[4]["state"]["link"]
        assert abs(first["threshold"]-threshold)<1e-5 and abs(first["input"]-dose)<1e-6
        assert first["weight"]==1 and first["at"]==3
        link=s["link"]
        if mode==0:
            expected=dose*(1+profile["retention"])
            assert abs(link["retained"]-expected)<1e-6,link
            when=9
        else:
            assert link["retained"]==0
            when=4
        broken=material=="glass"
        assert link["failed"]==broken,link
        breaks=[(e["tick"],e["cause"]) for e in s["events"] if e["kind"]==1]
        assert breaks==([(when,when+9)] if broken else []),breaks
        x=bodies(p,run)
        for name in verify_owners(b,x):
            assert max(map(abs,x[name]["velocity"]+x[name]["angularVelocity"]))==0,name
        p.call("run.restore",run=run,expectedTick=t,snapshot=snapshot,requestKey="restore")
        end=step(p,run,5,12,key="repeat")
        assert end["digest"]==rows[12]["digest"]
        stop(p,run,12)
        print(material,mode,"threshold",link["threshold"],"retained",link["retained"],"breaks",breaks)
        return dict(material=material,mode=mode,dose=dose,observations=rows)


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    opt=args.parse_args()
    summary=[check(name,mode) for name in ["glass","metal"] for mode in [0,1]]
    if opt.out:
        gb.write(opt.out,summary)
