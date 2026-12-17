"""Reduce the four measured controls by matching exact queued GPU frame IDs."""
import json
from pathlib import Path
from statistics import mean,median
import math
import sys

def stats(items):
    v=sorted(items)
    if not v:return dict(n=0)
    return dict(n=len(v),median=round(median(v),6),p95=round(v[math.ceil(.95*len(v))-1],6),
                mean=round(mean(v),6),zeros=v.count(0))

def reduce(base):
    data=json.loads((base/"timings.json").read_bytes())
    n=data["blocks"]
    assert n%2==0
    order=data["order"]
    for i in range(0,n,2):
        assert order[i%len(order)]==order[(i+1)%len(order)][::-1]
    result={k:v for k,v in data.items() if k!="all"}
    rows={}
    out=result["measurements"]={}
    for label,case in data["all"].items():
        trace=case["trace"]
        requested={r["frame"]:r["block"] for r in trace["slots"]}
        assert len(requested)==n*data["slots"]
        found={int(v[0]):v for v in trace["rows"] if int(v[0]) in requested}
        assert len(found)==sum(int(v[0]) in requested for v in trace["rows"])
        costs=rows[label]={name:[[] for i in range(n)] for name in ["frame","forward","visibility","sprite"]}
        for frame,block in requested.items():
            entries={"sprite":trace["passes"].get(str(frame))}
            if frame in found:
                packet=found[frame]
                entries.update(frame=packet[1],forward=packet[6],visibility=packet[7])
            for key,v in entries.items():
                if v is None:continue
                assert math.isfinite(v) and v>=0
                costs[key][block].append(v)
        out[label]={k:v for k,v in case.items() if k!="trace"}
        out[label].update(wanted=len(requested),count=len(found),missing=sorted(set(requested)-set(found)),
            ms={key:stats(sum(samples,[])) for key,samples in costs.items()})
    comparison=result["pairedMs"]={}
    for role in ["clear","policy"]:
        old=out["old-"+role]
        new=out["new-"+role]
        assert old["png"]==new["png"] and old["setup"]["digest"]==new["setup"]["digest"]
        diff=old["setup"]["bytes"]-new["setup"]["bytes"]
        assert diff==(4*result["width"]*result["height"] if role=="clear" else 0)
        pair=comparison[role]=dict(bytesSaved=diff)
        for key,a in rows["old-"+role].items():
            b=rows["new-"+role][key]
            signed=[]
            for i in range(0,n,2):
                sample=(a[i],b[i],a[i+1],b[i+1])
                if not all(sample) or (key!="sprite" and any(len(v)!=data["slots"] for v in sample)):continue
                signed.append(mean([mean(b[j])-mean(a[j]) for j in (i,i+1)]))
            pair[key]=dict(summary=stats(signed),positive=sum(x>0 for x in signed),values=[round(x,6) for x in signed])
        print(role,diff,pair["frame"])
    result["method"]="New minus old block means over complete pairs with reversed order. Missing pass timings remain absent. GPU stage windows can overlap."
    (base/"summary.json").write_text(json.dumps(result,indent=2)+"\n")

if __name__=="__main__":
    for folder in sys.argv[1:]:reduce(Path(folder))
