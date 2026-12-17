"""Saturate all 32 contact pages and inspect the entire committed interval."""
from game import *
from cascade import network
from bind import probe
from observe import SHARED
import argparse

def plate(p,n):
    b,_=network(mode="pinned",depth=3)
    b["records"]["net"]["Collection"].update(impulseScale=20.,impactRadius=10.)
    entities=probe(b)
    for i in range(n):
        # Each independent dynamic plate contacts the same 32 held pieces.
        body=dict(kind="dynamic",velocity=[0,0,-3.],mass=15.,layer=1,mask=16,
           shape=dict(type="box",halfExtents=[3.8,1.7,.07]),gravityScale=0,terrain=False)
        entities.append(dict(id=f"test{i:02}",components={},at=[0,1.92,.175],body=body))
    count=32*min(16,n)
    probes=[1,min(count,272),min(count,273),count]
    calls=[dict(tick=2,method="inspect",args={"target":"net"})]
    calls+=[dict(tick=2,method="event",args=dict(target="net",sequence=k)) for k in probes]
    calls+=[dict(tick=2,method="events",args=dict(target="net",after=k)) for k in range(0,count,32)]
    case=dict(ticks=1,terrain=dict(form="void",water="dry"),entities=entities)
    initial=p.call("plugin.run",id="destruction",case=case)["report"]
    root=initial["entities"]["net"]["components"]
    d,h=root["Dispatch"],root["History"]
    metrics={k:d[k] for k in ["impactCount","loadedBonds","contactCount","extraContacts","truncated","overflowBodies","status"]}
    metrics.update(initial["hooks"][0]["postPhysics"])
    assert h["sequence"]==d["contactCount"]==count
    assert d["truncated"]==32*(min(64,n)-min(16,n))
    assert d["overflowBodies"]==32*int(n>64)
    assert d["extraContacts"]==max(0,count-272)
    print(n,count,d["extraContacts"],metrics["fuel"],flush=True)
    sample=p.call("plugin.run",id="destruction",case=dict(case,ticks=2,calls=calls))["report"]
    methods=sample["methods"]
    status=methods[0]["result"]
    assert status["sequence"]==count and status["extraContacts"]==d["extraContacts"]
    ledger=p.call("script.run",source=SHARED+"""
const {h,e}=ctx.input
return destructionJournal("net",h,0,undefined,e)
""",input=dict(h=h,e=root["ContactTail"]),requestKey="s"+str(n))["result"]
    assert ledger["through"]==count and ledger["oldest"]==1 and not ledger["missed"]
    rows=ledger["rows"]
    assert len(rows)==count and len({item["id"] for item in rows})==count
    for seq,m in zip(probes,methods[1:]):
        check_event(rows[seq-1],m["result"])
    for i,m in enumerate(methods[1+len(probes):]):
        page=m["result"]
        assert page["count"]==32 and page["through"]==count
        for j in range(32):
            item={k:v[j] for k,v in page.items() if type(v) is list}
            check_event(rows[32*i+j],dict(item,available=True))
    assert all(e["tick"]==1 and e["kind"]==5 for e in rows)
    return dict(plates=n,metrics=metrics,pages=count//32,
             peakQuery=max(m["cost"]["fuel"] for m in methods),
             ordered=[(e["id"],e["cause"],e["part"],e["input"]) for e in rows])

def mixed(p):
 b,_=network(mode="pinned")
 target="net"
 root=b["records"][target]
 root["Debris"]["counts"][0]=16
 cfg=root["Debris"]
 entities=probe(b)
 for i in range(32):
    at=[0,1.92,.175 if i<16 else -.337]
    body=dict(kind="dynamic",velocity=[0,0,-3. if i<16 else 3.],mass=15.,layer=1,mask=16,
           shape=dict(type="box",halfExtents=[3.8,1.7,.07]),gravityScale=0,terrain=False)
    entities.append(dict(id=f"test{i:02}",components={},at=at,body=body))
 calls=[]
 for t in range(1,9):
    calls.append(dict(tick=t,method="cue",args=dict(target=target,revision=cfg["revision"],point=[1,1,0],request=t,material=cfg["materials"][0])))
    calls.append(dict(tick=t,method="inspect",args=dict(target=target)))
    calls.append(dict(tick=t,method="bursts",args=dict(target=target)))
    calls.append(dict(tick=t,method="landings",args=dict(target=target,sequence=1)))
    for offset in (0,513,768,1000):
        calls.append(dict(tick=t,method="events",args=dict(target=target,after=offset)))
 out=p.call("plugin.run",id="destruction",case=dict(ticks=8,terrain=dict(form="void",water="dry"),entities=entities,calls=calls))["report"]

 expected=[[1,0,0,1,0,0,False],[514,512,241,1,513,1,True],[515,0,0,1,514,2,True],
           [516,0,0,1,515,3,True],[1029,512,241,514,1028,3,False],[1030,0,0,514,1029,4,False],
           [1031,0,0,514,1030,5,False],[1032,0,0,514,1031,6,False]]
 observations=[]
 for i in range(0,len(calls),8):
    a,b,c,d,*pages=[r["result"] for r in out["methods"][i:i+8]]
    record=[b["sequence"],b["contacts"],b["extraContacts"],c["oldest"],c["through"],c["sources"],d["available"]]
    assert a["accepted"] and record==expected[i//8],record
    for start,page in zip([0,513,768,1000],pages):
        after=max(start,c["oldest"]-1)
        assert page["missed"]==after-start
        assert page["count"]==min(32,max(0,b["sequence"]-after))
        for k in range(page["count"]):
            seq=page["sequence"][k]
            assert seq==after+k+1
            assert page["cosmetic"][k]==(seq==1 or 514<=seq<=516 or seq>=1029)
    observations.append(record)
 print("Paired overflow and cosmetic cursors matched",flush=True)
 return observations

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    with gb.sandbox() as p:
        assemble.install(p,["destruction"])
        runs=[plate(p,n) for n in (8,10,16,32,64,65)]
        transitions=mixed(p)
    if args.out:gb.write(args.out,dict(runs=runs,transitions=transitions))
