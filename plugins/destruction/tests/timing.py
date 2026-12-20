"""Measure a sealed crossing export, separate from detached deterministic checks."""
from pathlib import Path
import argparse
import json
import os
import statistics
import subprocess
import time


def inputs(seconds,active):
    # Six seconds per journey. Times are wall-clock fractions on real keys.
    rows=[]
    for j in range(max(1,int(seconds/6))):
        for dt,key in ((.24,"KeyE"),(1.38,"Space"),(3.1,"KeyC"),(4.92,"KeyR")):
            at=6*j+dt
            if at>=seconds or not active and key!="KeyC":continue
            rows.append(dict(at=at/seconds,key=key))
    return rows


def measure(root,destination,profile,warm,seconds):
    route=json.loads((root/"route.json").read_text())
    sdk=Path(os.environ["ENGINE_HOME"])
    duration=seconds if warm else 4
    args=dict(build=route["build"],profile=profile,scale=1,seconds=duration,warm=warm,
              start="begin",actions=inputs(duration,"destruction" in route["lock"]))
    request=dict(operation="profile.measure",args=args)
    destination.mkdir(parents=True,exist_ok=False)
    (destination/"request.json").write_text(json.dumps(request,indent=2)+"\n")
    before=time.monotonic()
    subprocess.run(["node",sdk/"tests/runtime/measure.mjs",root/"web",destination],check=True,text=True,
              input=json.dumps(request),timeout=duration+250)
    data=json.loads((destination/"report.json").read_text())
    if data["build"]!=route["build"] or data.get("errors") or "metrics" not in data:
        raise RuntimeError(str(data.get("errors",data.get("reason",data["build"]))))
    if len(data["actions"])!=len(args["actions"]):raise RuntimeError("Incomplete input route")
    status={k:data.get(k) for k in ["build","profile","verdict","browser","platform","adapter","metrics","checks"]}
    status.update(path=destination.name,seconds=duration,warm=warm,elapsed=time.monotonic()-before,
                  attempts=len(data["actions"]))
    missing=[c["assert"] for c in data["checks"] if not c["pass"]]
    print(destination.name,status["verdict"],missing,data["metrics"]["p95"],flush=True)
    return status


def stats(rows):
    summary={}
    for mode in ("standard","compact"):
        series=[r for r in rows if r["profile"]==mode]
        if not series:continue
        entry={}
        for kind,warm in [("cold",False),("warm",True)]:
            raw=[r for r in series if r["warm"]==warm]
            if not raw:continue
            metrics={}
            for k in ("firstMs","firstPlayableMs","inputMs","p50","p95","p99","over50","over100",
                      "simulation","vm","gpu","gi","gpuBytes","probeBytes","wasm","wire","ticks"):
                values=[r["metrics"][k] for r in raw if r["metrics"][k] is not None]
                metrics[k]=dict(count=len(values),median=statistics.median(values),peak=max(values)) if values else None
            entry[kind]=dict(runs=len(raw),metrics=metrics,
                misses=sorted({c["assert"] for r in raw for c in r["checks"] if c["pass"] is False}),
                unavailable=sorted({c["assert"] for r in raw for c in r["checks"] if c["pass"] is None}))
        summary[mode]=entry
    return summary


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("project",type=Path)
    p.add_argument("output",type=Path)
    p.add_argument("--extended",action="store_true",help="Five cold opens and five warm 60 s routes on both profiles")
    a=p.parse_args()
    root=a.project.resolve()
    out=a.output.resolve()
    out.mkdir(parents=True,exist_ok=False)
    rows=[]
    for iteration in range(5 if a.extended else 1):
        for warm in (False,True):
            for profile in (["standard","compact"] if iteration%2==0 else ["compact","standard"]):
                name=profile+("-warm-" if warm else "-cold-")+str(iteration+1)
                rows.append(measure(root,out/name,profile,warm,60 if a.extended else 8))
                (out/"summary.json").write_text(json.dumps(dict(rows=rows,summary=stats(rows)),indent=2)+"\n")
