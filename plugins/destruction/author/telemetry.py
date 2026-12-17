"""Read the committed journal every tick. Timings come from a separate instrumented replay."""
from collections import Counter
from pathlib import Path
import math
from library import read,write
from observe import SHARED
from solid import check,digest

FORMAT="destruction-run-1"

_COLLECT=SHARED+"""
const {run,target,first,last,after}=ctx.input
const samples=[],events=[]
let head=after,digest=null
for(let t=first;t<=last;t++){
 const result=await call("run.step",{run,expectedTick:t-1,ticks:1,requestKey:ctx.task+"/"+t})
 if(result.tick!==t)throw Error("Trial could not commit tick "+t)
 const v=await call("play.actors",{run,id:target,fields:["extensions"]})
 const data=v.rows.find(x=>x.id===target)?.extensions?.destruction
 if(v.tick!==t||!data?.History)throw Error("Missing committed Destruction data on "+target+" at "+t)
 const batch=destructionJournal(target,data.History,head,undefined,data.ContactTail)
 if(batch.through<head||batch.missed)throw Error("Journal overrun at tick "+t+" lost "+batch.missed)
 for(const e of batch.rows)events.push(e)
 head=batch.through
 digest=result.digest
 samples.push({tick:t,through:head,...destructionCounters(data)})
}
return {events,samples,digest,through:head}
"""


def collect(p,run,target,observations,trial):
    """Yield checkpoints as each is reached so the caller can inspect active owners."""
    head=t=0
    for end in observations:
        while t<end:
            data=dict(run=run,target=target,first=t+1,last=min(t+12,end),after=head)
            result=p.call("script.run",source=_COLLECT,input=data,requestKey="trial/"+digest(data)[:20])["result"]
            trial["events"].extend(result["events"])
            trial["samples"].extend(result["samples"])
            head=result["through"]
            t=data["last"]
            check(head==len(trial["events"]) and t==len(trial["samples"]),
                  "trial.history",t,"Missing events or ticks")
        v=p.call("play.inspect",run=run)
        check((v["tick"],v["digest"])==(end,result["digest"]),"trial.changed",end,"Run advanced while inspecting")
        yield dict(tick=end,digest=v["digest"],state=v["state"],through=head)


def distribution(xs):
    xs=sorted(xs)
    if not xs:return None
    return dict(n=len(xs),p50=xs[math.ceil(.5*len(xs))-1],p95=xs[math.ceil(.95*len(xs))-1],
                peak=xs[-1],mean=sum(xs)/len(xs))
def report(trial,profile):
    samples=trial["samples"]
    events=trial["events"]
    def peak(group,key):
        rows=[r for r in samples if r.get(group)]
        if not rows:return None
        at=max(rows,key=lambda x:x[group][key])
        return dict(value=at[group][key],firstTick=at["tick"])
    simulation={k:peak("simulation",k) for k in ("actors","active","sleeping","awake","pending",
                   "contacts","impacts","affected","dropped","extraContacts","overflowBodies")}
    emitters={k:peak("emitters",k) for k in ("allocated","dropped","evicted","expired","cleaned","sources")}
    changes={e["tick"] for e in events if e["kind"] in (1,2,3,8,9)}
    times={}
    for row in profile["samples"]:
        for name,ms in row["values"].items():
            if not name.startswith("cpu."):continue
            bucket="changing" if row["tick"] in changes else "other"
            times.setdefault(name,dict(changing=[],other=[]))[bucket].append(ms)
    costs={label:{k:distribution(v) for k,v in groups.items()} for label,groups in times.items()}
    coverage=dict(mode=profile["profile"]["mode"],clock=profile["profile"]["clock"],
                 device=profile["device"],clockTicks=len(profile["samples"]),gameTicks=len(samples),
                 scope="Whole-engine stages, including scripts. Changes are ticks with a break, detach, restore, repair or anchor event.",
                 unavailable=list(profile["profile"]["unavailable"])+["Isolated plugin CPU time on this SDK"])
    return dict(simulation=simulation,emitters=emitters,changes=sorted(changes),
                events=dict(Counter(e["event"] for e in events)),cpuMs=costs,coverage=coverage,
                wholeReplay=profile["metrics"].get("cpu.tick"),vmMemory=profile.get("vmMemory"))


def seal(job,trial,profile,route,source):
    check(profile["digest"]==route["checkpoints"][-1]["digest"],"trial.diverged",job,
          "Instrumented replay and recorded game differ")
    tag=dict(format=FORMAT,source=source,revision=route["revision"],build=route["build"],
             solver=route["lock"]["destruction"]["sha256"],final=profile["digest"],
             input=profile["inputDigest"],ticks=len(trial["samples"]))
    body=dict(tag=tag,events=trial["events"],samples=trial["samples"],profile=report(trial,profile))
    body["integrity"]=digest(body)
    write(Path(job)/"trace.json",body)
    return body
def query(job,*,profile=False,after=0,limit=32,kind=None,part=None,integrity=None):
    data=read(Path(job)/"trace.json")
    stamp=data.pop("integrity")
    check(data["tag"]["format"]==FORMAT and stamp==digest(data),"trace.integrity",job,"Inconsistent trial trace")
    check(integrity is None or integrity==stamp,"trace.stale",job,"Trace identity changed",integrity=stamp)
    result=dict(tag=data["tag"],integrity=stamp)
    if profile:
        return dict(result,profile=data["profile"])
    events=data["events"]
    check(0<=after<=len(events) and 1<=limit<=96,"trace.range",after,
            "Choose an existing sequence offset and a limit of 1–96")
    selected=[e for e in events[after:] if kind in (None,e["event"]) and part in (None,e["part"])]
    more=len(selected)>limit
    rows=selected[:limit]
    cursor=rows[-1]["sequence"] if more else len(events)
    return dict(result,rows=rows,after=cursor,through=len(events),more=more)
