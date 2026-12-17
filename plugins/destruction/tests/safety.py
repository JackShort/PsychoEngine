"""Atomicity under stale IDs, pool failures, contention and missing handoffs."""
from game import *
from bind import probe
import argparse

ENTRY="""
shape("visitor",[.5,1.2,1.8],{kind:"box",size:[.4,.7,.3],color:"#b8a14b"},
 {Driver:{},Body:{kind:"kinematic",shape:{type:"box",halfExtents:[.2,.35,.15]}}})
"""
RACE="""
function step(f){
 const {target,revision}=collection
 const x=f.extension("destruction"),d=x.methods,actors={},s=f.state,t=f.tick
 const bond=Object.values(collection.bonds)[0]
 const change=destructionStep(f,collection,actors,x)
 if(t===1)d.apply("small",{target,revision,request:1,bond,amount:.03})
 if(t===2)d.detach("cut",{target,revision,request:2,group:2,cause:101})
 if(t===3)d.impulse("kick",{target,revision,request:3,group:2,
      point:[.5,1.2,0],vector:[MOMENTUM,0,0]})
 if(t===11) {
    d.restore("before",{target,revision,request:4,group:2})
    actors.visitor={translation:[.5,1.2,0],snap:true}
 }
 if(t===13)d.restore("retry",{target,revision,request:4,group:2})
 if(t===15)actors.visitor={translation:[.5,1.2,2],snap:true}
 if(t===17)d.restore("after",{target,revision,request:5,group:2})
 for(const k of ["small","cut","kick","before","retry","after","handoff"+target])
    if(f.results[k])s[k]=f.results[k]
 const part=x.read(target,"Collection").part[1]
 const path=d.support({target,part})
 const clearance=d.clearance({target,group:2})
 s.check={clearance,status:d.inspect({target}),link:d.connection({target,bond}),
    change:change.changing,code:change.code,
    support:{part,anchor:path.anchor,pins:path.pins,reachable:path.reachable,
      parts:path.parts.slice(0,path.count),joins:path.bonds.slice(0,Math.max(0,path.count-1))}}
 return {actors}
}
return {step}
"""


def race(export=None):
    b=panel("concrete",body=dict(linearDamping=0,angularDamping=0,canSleep=False))
    actor=b["actors"]["panel.piece2"]
    game=RACE.replace("MOMENTUM",str(24*actor["body"]["mass"]))
    with gb.sandbox() as p:
        rev=world(p,b,game,extras=ENTRY,options=dict(play=dict(physics=dict(gravity=[0,0,0]))))
        run=start(p,rev,export)
        t=0
        shots={}
        for end in [1,2,3,4,10,11,12,13,14,15,16,17,18,19,21]:
            row=step(p,run,t,end)
            t=end
            slots=bodies(p,run)
            row.update(owners=verify_owners(b,slots),visitor=slots["visitor"]["translation"])
            shots[t]=row
            if t==11:
                snap=p.call("run.snapshot",run=run,expectedTick=t,requestKey="intervene")["snapshot"]
        values={k:v["state"]["check"] for k,v in shots.items()}
        s=shots[21]["state"]
        assert s["before"]==dict(accepted=True,affected=1,effective=12,code=0),s
        assert s["retry"]==dict(accepted=False,affected=0,effective=0,code=8),s
        assert values[11]["clearance"]["clear"] and values[12]["clearance"]["code"]==8
        assert values[12]["code"]==8 and not values[12]["change"]
        assert values[13]["status"]["status"]==8 and values[13]["status"]["pending"]==0
        assert values[10]["link"]==values[14]["link"] and values[10]["link"]["retained"]>0
        assert values[2]["support"]["pins"]==1 and values[2]["support"]["reachable"]==3
        assert len(values[2]["support"]["joins"])==1 and values[2]["support"]["parts"][-1]==values[2]["support"]["anchor"]
        assert values[4]["support"]["reachable"]==2 and not values[4]["support"]["anchor"]
        assert values[21]["support"]==values[2]["support"]
        assert s["after"]["effective"]==18 and values[19]["link"]["retained"]==0
        assert all(set(row["owners"])=={"panel.pin0","panel.pin1" if k<3 or k>=18 else "panel.piece2"}
                   for k,row in shots.items())
        p.call("run.restore",run=run,expectedTick=t,snapshot=snap,requestKey="correct")
        t=11
        for end in [12,14,17,18,21]:
            row=step(p,run,t,end,key="again")
            t=end
            assert row["digest"]==shots[t]["digest"]
        stop(p,run,t)
        if export:
            route(p,export,rev,list(shots.values()),dict(captures=[1,10,12,18],ids=list(b["actors"]),total=21))
        return shots


def public_failures():
    import guestproof
    grants=json.loads((ROOT.parents[1]/"permissions.json").read_text())["destruction"]
    with gb.sandbox() as p:
        permitted=sorted(set(grants)-{"body.actuate"})
        denied=p.call("plugin.package.install",path=str(ROOT),base=p.base,requestKey="partial",
                      allow={"destruction":permitted},reject="grant for destruction must exactly match")
        assert p.call("session.attach")["revision"]==p.base
        report=guestproof.load(p,ROOT,p.base,{"destruction":grants})
        b=panel(pool=[])
        rev=b["controller"]["revision"]
        queries=[]
        def call(kind,seq,**params):
            revision=params.pop("revision",rev)
            queries.append(dict(tick=1,method=kind,args=dict(target="panel",request=seq,revision=revision,**params)))
        call("apply",1,amount=.02)
        call("apply",1,amount=.02)
        call("apply",1,amount=.021)
        call("detach",1,group=2)
        call("detach",2,group=2)
        call("apply",2,revision=rev^8,amount=1)
        call("apply",2,shape=1,extent=[0,0,0])
        call("apply",2,shape=2,point=[6,0,0],extent=[1,1,1])
        call("impulse",2,group=2,vector=[1,1,1])
        stone=b["records"]["panel"]["Debris"]["materials"][0]
        call("cue",1,material=stone)
        call("cue",1,material=stone)
        call("cue",1,material=stone,water=True)
        call("cue",2,material=0)
        call("cue",2,material=stone)
        call("cue",1,material=stone)
        inspect=dict(tick=1,method="inspect",args=dict(target="panel"))
        probe_case=dict(entities=probe(b),ticks=1,calls=queries+[inspect])
        package=p.call("plugin.run",id="destruction",case=probe_case)["report"]
        answers=[row["result"] for row in package["methods"]]
        codes=[row["code"] for row in answers[:-1]]
        assert codes==[0,0,3,3,6,2,4,5,12,0,0,3,5,0,3],answers
        assert answers[-1]["active"]==0 and answers[-1]["supported"]==3 and answers[-1]["sequence"]==2
        assert answers[0]==answers[1] and answers[9]==answers[10]
        pristine=guestproof.verify_module(p,p.base,"pristine")
        restored=guestproof.withdraw(p,report,"destruction")
        assert guestproof.verify_module(p,restored["removed"],"after")==pristine
        return dict(denied=denied["code"],codes=codes,final=answers[-1],pristine=pristine,
                    mcp=report["mcpFixtures"],first=report["revision"],**restored)


OMIT="""
function step(f) {
 const d=f.extension("destruction").methods
 if(f.tick===1)d.detach("cut",{target:collection.target,revision:collection.revision,request:1,group:2})
 // Omit the adapter. The guest refuses the partial change.
 return {actors:{}}
}
return {step}
"""


def missing_handoff():
    with gb.sandbox() as p:
        b=panel()
        rev=world(p,b,OMIT)
        run=start(p,rev)
        before=step(p,run,0,1)
        physics=bodies(p,run)
        owners=verify_owners(b,physics)
        for attempt in [1,2]:
            failed=p.call("run.step",run=run,ticks=1,expectedTick=1,requestKey="staged"+str(attempt))
            assert "status 51" in failed["error"] and failed["tick"]==failed["failure"]["lastValidTick"]==1
            assert failed["digest"]==before["digest"] and bodies(p,run)==physics
        stop(p,run,1)
        return dict(failure=failed["error"],owners=owners,unchanged=before["digest"])


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    args.add_argument("--web",type=Path)
    opt=args.parse_args()
    if opt.web:
        opt.web.mkdir(parents=True)
    errors=public_failures()
    omitted=missing_handoff()
    print("Retries, conflicts and permissions",errors["codes"],"partial switch",omitted["failure"],flush=True)
    charts=race(opt.web)
    print("Rechecked occupation between proposal and handoff",len(charts),"samples")
    if opt.out:
        gb.write(opt.out,dict(rollback=omitted,contracts=errors,repair=charts))
