"""Pulse ordering, overlapping sustained fields, pin loss and connection repair."""
import argparse
from game import *
from bind import probe
from bonds import PRESETS


def fields(p):
    b=panel("metal")
    c=b["controller"]
    bond=next(iter(c["bonds"].values()))
    env=dict(target=c["target"])
    calls=[]
    def add(tick,method,**args):
        command=dict(args)
        if "request" in command:
            command.update(revision=c["revision"])
        calls.append(dict(tick=tick,method=method,args=dict(env,**command)))
    for n,duration,delay,mode,amount in [
        (1,2,4,0,.2),(2,6,1,0,.04),(3,2,2,0,.02),(4,1,7,2,.16),(5,2,1,3,0)]:
        add(1,"apply",request=n,cause=1000+n,duration=duration,delay=delay,mode=mode,amount=amount)
    add(2,"cancel",field=1,request=5)
    add(2,"field",field=1)
    # Recycle the first slot with the latest request. Subtraction must happen
    # after smaller request IDs, independent of storage order.
    add(2,"apply",request=6,duration=3,delay=1,mode=4,amount=.03,cause=1006)
    for tick in range(2,10):
        add(tick,"connection",bond=bond)
    for n in [1,2,3,4,6]:
        add(9,"field",field=n)
    case=dict(entities=probe(b),ticks=9,calls=calls)
    out=p.call("plugin.run",id="destruction",case=case)["report"]
    again=p.call("plugin.run",id="destruction",case=case)["report"]
    assert out["stateDigest"]==again["stateDigest"] and out["methods"]==again["methods"]
    import hashlib
    assert out["entities"]==again["entities"] and out["channels"]==again["channels"]
    observed=hashlib.sha256(json.dumps(out["entities"],sort_keys=True,allow_nan=False).encode()).hexdigest()
    actual=[m["result"] for m in out["methods"]]
    assert [r["effective"] for r in actual[:5]]==[5,2,3,8,0]
    assert actual[4]["code"]==10 and actual[5]["accepted"]
    assert not actual[6]["active"] and actual[6]["reason"]==2
    assert actual[7]["effective"]==3
    history=actual[8:16]
    base=history[0]["threshold"]
    retention=PRESETS["metal"]["retention"]
    estimate=0.
    for tick,row in enumerate(history,1):
        if 2<=tick<=7:estimate=retention*estimate+.04
        if 3<=tick<=4:estimate=retention*estimate+.02
        if 3<=tick<=5:estimate=max(0,estimate-.03)
        assert abs(row["retained"]-estimate)<.000001,(tick,row,estimate)
        assert abs(row["threshold"]-(base-.16*(tick>=8)))<.000001
        if 3<=tick<=5:assert row["cause"]==1006
        if tick>=8:assert row["cause"]==1004
        assert not row["failed"]
    last=actual[16:]
    assert not last[0]["available"]
    assert [v["reason"] for v in last[1:]]==[1,1,1,1]
    assert [v["last"] for v in last[1:]]==[7,4,8,5]
    assert all(v["weights"][0]==1 and v["affected"][0]==1 for v in last[1:])
    return dict(state=observed,requests=actual[:8],links=history,fields=last,
                tickCap=4,stableOrder=True)


GAME="""
function step(f){
 const {target,revision}=collection
 const x=f.extension("destruction"),d=x.methods,actors={},s=f.state,t=f.tick
 const bond=Object.values(collection.bonds)[0]
 const part=x.read(target,"Collection").part[1]
 destructionStep(f,collection,actors,x)
 if(t===2)d.anchor("second",{target,revision,group:2,request:1})
 if(t===4)d.detach("joint",{target,revision,bond,request:2,cause:17})
 if(t===6)d.connect("attach",{target,revision,bond,request:3})
 if(t===8)d.anchor("release",{target,revision,group:2,release:true,request:4})
 if(t===10)d.apply("weak",{target,revision,bond,request:5,mode:2,amount:.04})
 if(t===11)d.apply("wind",{target,revision,bond,request:6,mode:0,amount:.001,delay:6,duration:9})
 if(t===13)d.restore("reset",{target,revision,request:7})
 if(t===16)d.detach("side",{target,revision,bond,request:8,cause:88})
 if(t===18)d.connect("invalid",{target,revision,bond,request:9})
 if(t===19)d.anchor("conflict",{target,revision,group:2,request:9})
 for(const [k,v] of Object.entries(f.results))s[k]=v
 const path=d.support({target,part})
 const schedule=d.field({target,field:6})
 s.field={active:schedule.active,reason:schedule.reason}
 s.pins=path.pins
 s.reached=path.reachable
 s.hops=path.count?path.count-1:-1
 s.info=d.inspect({target})
 s.link=d.connection({target,bond})
 s.events=s.events||[]
 while(s.events.length<s.info.sequence&&s.events.length<24)
    s.events.push(d.event({target,sequence:s.events.length+1}))
 return {actors}
}
return {step}
"""
def connections(p):
    b=panel()
    revision=world(p,b,GAME,options=dict(play=dict(physics=dict(gravity=[0,0,0]))))
    run=start(p,revision)
    observations={}
    t=0
    for end in [2,4,6,8,10,12,15,18,20]:
        snap=step(p,run,t,end)
        t=end
        observations[t]=snap["state"]
        assert len(verify_owners(b,bodies(p,run)))==2
    stop(p,run,t)
    final=observations[20]
    for name in ["second","joint","attach","release","weak","wind","reset","side"]:
        assert final[name]["accepted"],(name,final[name])
    assert final["invalid"]["code"]==9 and final["conflict"]["code"]==9
    assert [x["pins"] for x in observations.values()]==[1,3,2,3,1,1,1,0,0]
    assert [x["hops"] for x in observations.values()]==[1,0,0,0,1,1,1,-1,-1]
    assert observations[6]["link"]["failed"] and not observations[8]["link"]["failed"]
    assert observations[12]["field"]["active"] and observations[15]["field"]["reason"]==3
    assert abs(observations[10]["link"]["threshold"]-observations[12]["link"]["threshold"]-.04)<.00001
    assert observations[15]["link"]["threshold"]==observations[10]["link"]["threshold"]
    assert [(x["tick"],x["kind"]) for x in final["events"] if x["kind"] in (1,2,8,9)]==[
       (3,9),(5,1),(7,8),(9,9),(17,1),(17,2)]
    print("Assignment, disconnection, relink, release and partial repair",len(final["events"]),"events")
    return observations


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    with gb.sandbox() as p:
        grants=json.loads((ROOT.parents[1]/"permissions.json").read_text())["destruction"]
        p.call("plugin.package.install",base=p.base,id="destruction",path=str(ROOT),requestKey="fields",
            allow={"destruction":grants})
        reports=dict(fields=fields(p))
        print("Timed fields",reports["fields"]["state"],flush=True)
    with gb.sandbox() as p:
        reports["connections"]=connections(p)
    if args.out:gb.write(args.out,reports)
