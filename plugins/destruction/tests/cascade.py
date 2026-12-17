"""Bounded structural propagation from a single command on the maximum graph."""
from game import *
from bind import adjacency,components,labels,probe
from bridge import block,join
import argparse

def network(n=32,depth=3,rate=1,mode="pinned",omit=None):
    keys=[f"unit{i:02}" for i in range(n)]
    sections=[block(k,[(i%8-3.5)*.85,3-(i//8)*.72,0],[.75,.62,.19])
              for i,k in enumerate(keys)]
    joins=[]
    for i,u in enumerate(keys):
        for j in range(1,depth+1):
            k=(i+j)%n
            a,b=[sections[l]["source"]["centre"] for l in [i,k]]
            joins.append(join(f"strap{i:02}_{k:02}",u,keys[k],(a[0]+b[0])*.5,(a[1]+b[1])*.5))
    anchor=(keys if mode=="pinned" else keys[:1] if mode=="root" else [])
    asset,_=prepare(dict(id="net",regions=sections,material="metal",joins=joins,
                         anchors=[dict(group=k) for k in anchor]))
    links=sorted(asset["bonds"],key=lambda e:e["key"])
    edges=[1<<keys.index(e["first"])|1<<keys.index(e["second"]) for e in links]
    layout={}
    pool=set()
    pins=(1<<len(anchor))-1
    for k in sorted({*range(0,len(edges),rate),len(edges)}):
        loose={m for m in components(adjacency(keys,edges[k:])) if not m&pins}
        pool.update(loose)
        layout[k]=dict(loose=sorted(loose),supported=((1<<n)-1)^sum(loose))
    assert len(pool)<=63
    slots=[labels(keys,m) for m in sorted(pool) if m!=omit]
    b=binding(asset,pool=slots,free=not anchor,mask=1,rate=rate,
              body=dict(terrain=False,gravityScale=0))
    return b,layout
def pulse(p,b,fields=False):
    cfg=b["controller"]
    payload=dict(target=cfg["target"],revision=cfg["revision"],mode=3,cause=691,
                 request=1,amount=1)
    calls=[dict(method="apply",tick=1,args=payload)]
    if fields:
        calls=[dict(method="apply",tick=1,args=dict(payload,mode=0,cause=500+i,
                 request=i+1,amount=.0001,duration=2,delay=1)) for i in range(4)]
    fixture=dict(ticks=3 if fields else 1,entities=probe(b),calls=calls,terrain=dict(form="void",water="dry"))
    result=p.call("plugin.run",id="destruction",case=fixture)["report"]
    stats=dict(commands=[r["result"] for r in result["methods"]],
               fuel=[r["cost"]["fuel"] for r in result["methods"]],hooks=result["hooks"])
    print("graph",cfg["n"],len(cfg["bonds"]),b["slots"],b["records"][cfg["target"]]["Collection"]["rate"],
      "command",stats["fuel"][0],stats["commands"][0],
      "cost",[(r["prePhysics"]["fuel"],r["postPhysics"]["fuel"]) for r in stats["hooks"]],flush=True)
    stats["pending"]=result["entities"]["net"]["components"]["Dispatch"]["pending"]
    return stats

def run(p):
    assemble.install(p,["destruction"])
    results={}
    for mode,rate in [("pinned",96),("pinned",8),("pinned",1),("root",1),("free",1)]:
        b,layout=network(rate=rate,mode=mode)
        stats=pulse(p,b)
        assert stats["commands"][0]["accepted"] and stats["pending"]==96
        results[f"{mode}-{rate}"]=stats
    results["overlap"]=pulse(p,b,True)
    assert all(r["accepted"] for r in results["overlap"]["commands"])
    assert results["overlap"]["pending"]==0
    # Eliminate a transient partition, leaving initial and final bodies valid.
    transient=[m for row in layout.values() for m in row["loose"]
               if m not in layout[0]["loose"] and m not in layout[96]["loose"]]
    b,_=network(rate=1,mode="free",omit=transient[len(transient)//2])
    fail=results["missing-intermediate"]=pulse(p,b)
    assert fail["commands"][0]["code"]==6 and fail["pending"]==0
    return results

LIVE="""
function step(f){
 const x=f.extension("destruction"),d=x.methods,s=f.state,t=f.tick
 const {target,revision}=collection,actors={}
 const swap=destructionStep(f,collection,actors,x)
 if(t===3)d.apply("open",{target,revision,request:1,mode:3,amount:1,cause:691})
 if(f.results.open)s.ack=f.results.open
 const r=d.inspect({target})
 s.topology=r.topology
 s.pending=r.pending
 s.active=r.active
 while(s.cursor<r.sequence){
    const e=d.event({target,sequence:++s.cursor})
    if(!e.available)throw Error("Overrun in assembly journal")
    if(e.kind===1){
       if(e.cause!==691||e.tick!==4+s.order.length)throw Error("Unplanned release")
       s.order.push(e.bond)
    }
    if(e.kind===2)s.loose.push([e.tick,e.id])
 }
 if(swap.changing){
   let supported=0
   const loose=[]
   for(let i=0;i<collection.n;i++){
      const spec=collection.bodies[swap.next[i]]
      if(spec.dynamic){if(!loose.includes(spec.members))loose.push(spec.members)}
      else supported=(supported|spec.members)>>>0
   }
   s.prediction={supported,loose:loose.sort((a,b)=>a-b),tick:t}
   s.count++
 }
 return {actors}
}
return {step}
"""

def live(p,folder):
    b,expected=network(mode="root")
    # An independent connected-component oracle checks every handoff,
    # including releases that have no visible effect yet.
    compact={k:[m["supported"],m["loose"]] for k,m in expected.items()}
    code=LIVE.replace("   s.count++","""
   s.count++
   const [pinned,free]=oracle[s.count]
   if(pinned!==supported||free.length!==loose.length||free.some((v,i)=>v!==s.prediction.loose[i]))
      throw Error("Unexpected partition at "+s.count)
""")
    cfg=b["controller"]
    program="const oracle="+json.dumps(compact,separators=(",",":"))+"\n"
    rev=world(p,b,code,functions=program,state=dict(order=[],loose=[],cursor=0,count=0),
         options=dict(eye=[1.8,3.2,9],focus=[0,1.92,0],fov=38))
    run=start(p,rev,folder)
    rows={}
    t=0
    for end in [1,3,4,11,24,35,48,51,59,69,78,79,80,82,84,86,88,89,91,93,95,97,98,99,100,102]:
        row=step(p,run,t,end)
        t=end
        owners=verify_owners(b,bodies(p,run))
        row["owners"]=owners
        s=row["state"]
        received=max(0,min(t-3,96))
        assert s["count"]==received
        observed=sorted(cfg["bodies"][id]["members"] for id in owners if cfg["bodies"][id]["dynamic"])
        assert observed==expected[received]["loose"]
        if t>3:
            assert s["pending"]==max(0,97-received) if t<=99 else not s["pending"]
            assert s["order"]==sorted(cfg["bonds"].values())[:min(t-4,96)]
        if t in [4,48,79,88,99,102]:print(t,received,s["pending"],len(observed),flush=True)
        rows[t]=row
        if t==51:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="pending")["snapshot"]
    assert s["ack"]["accepted"] and s["ack"]["affected"]==96
    assert s["active"]==31 and s["topology"]==96
    assert len(set(k for _,k in s["loose"]))==len(s["loose"])
    p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
    t=51
    for end in [78,91,98,99,102]:
        assert step(p,run,t,end,key="again")["digest"]==rows[end]["digest"]
        t=end
    stop(p,run,t)
    print("Cascade matched",s["topology"],len(s["loose"]),s["active"],flush=True)
    if folder:route(p,folder,rev,list(rows.values()),dict(ids=list(b["actors"]),captures=[3,48,78,88,99]))
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--cost-only",action="store_true")
    args=parser.parse_args()
    with gb.sandbox() as p:stats=run(p)
    if args.out:gb.write(args.out/"cost.json",stats)
    if not args.cost_only:
        with gb.sandbox() as p:live(p,args.out)
