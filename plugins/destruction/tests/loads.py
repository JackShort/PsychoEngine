"""Bounded post-physics load reduction and nearest-member attribution."""
from game import *
from cascade import network
from bind import probe
import argparse

def contacts(p,together=True,depth=1,n=16):
    b,_=network(mode="free" if together else "pinned",depth=depth)
    b["records"]["net"]["Collection"].update(impulseScale=20.,impactRadius=10.)
    entities=probe(b)
    for i in range(n):
        # The test weights collide only with the panel, never one another.
        x=(i%8-3.5)*.85
        y=3-((i%32)//8)*.72
        body=dict(kind="dynamic",velocity=[0,0,-3.],mass=5.5 if i==31 else 1.5,layer=1,mask=16,
                  shape=dict(type="box",halfExtents=[.07,.07,.07]),gravityScale=0,terrain=False)
        entities.append(dict(id=f"test{i:02}",components={},at=[x,y,.175],body=body))
    case=dict(ticks=1,terrain=dict(form="void",water="dry"),entities=entities)
    out=p.call("plugin.run",id="destruction",case=case)["report"]
    root=out["entities"]["net"]["components"]
    d,h=root["Dispatch"],root["History"]
    metrics={k:d[k] for k in ["impactCount","loadedBonds","contactCount","truncated","overflowBodies","status"]}
    metrics.update(out["hooks"][0]["postPhysics"])
    keys=root["Collection"]["part"]
    measured=sorted(keys.index(part) for j,part in enumerate(h["part"]) if h["kind"][j]==5)
    print(together,depth,n,d["truncated"],d["overflowBodies"],metrics["fuel"],measured,flush=True)
    return dict(metrics=metrics,parts=measured,contacts=h["input"][:h["sequence"]])

def run():
    reports=[]
    with gb.sandbox() as p:
        assemble.install(p,["destruction"])
        for config in [(True,1,8),(True,3,16),(True,3,32),(True,3,65),(False,3,32)]:
            a=contacts(p,*config)
            b=contacts(p,*config)
            assert a==b
            packed,depth,n=config
            metrics=a["metrics"]
            subjects=min(n,16) if packed else n
            assert metrics["status"]==0 and metrics["fuel"]<metrics["fuelLimit"]
            assert metrics["impactCount"]==metrics["contactCount"]==subjects
            assert metrics["loadedBonds"]==depth*32
            assert metrics["truncated"]==min(64,n)-subjects
            assert metrics["overflowBodies"]==int(n>64)
            if n==subjects:assert a["parts"]==list(range(n))
            else:assert 31 in a["parts"] and len(a["parts"])==subjects
            reports.append(dict(single=packed,loads=n,bonds=depth*32,**a))
    return reports

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    rows=run()
    if args.out:gb.write(args.out,rows)
