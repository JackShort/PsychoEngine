"""Measure a sealed player using the pinned SDK's receiver and GPU timestamps.

The quick protocol exercises both graphics profiles on all four routes. The
extended protocol takes five cold measurements and five warm 60-second tours.
The optional ensemble subject requires its own private game export.
"""
from argparse import ArgumentParser
import json
from pathlib import Path
import os
import subprocess

KIT=Path(os.environ["ENGINE_HOME"])/"tests/plugins"
PROJECTS=("demo","baked","muster","independent")
MODES=("standard","compact")


def trial(source,dest,mode,kind,seconds):
    target=source.stem
    crowd=target in ("muster","independent")
    demo=json.loads(source.read_text())
    route=([(.26,"KeyC"),(.62,"KeyC"),(.8,"KeyC")] if crowd else
           [(.22,"KeyX"),(.37,"KeyT"),(.51,"KeyD"),(.65,"KeyC"),(.79,"KeyL"),(.87,"KeyR")])
    args=dict(build=demo["build"],profile=mode,scale=1)
    if kind=="gi":
        operation="gi.cost"
        args.update(tick=40,pairs=48,camera=(
            dict(eye=[0,71,68],target=[0,1,0],fov=60) if target=="ensemble" else
            dict(eye=[4.83,2.39,10.95],target=[3.22,1.67,8.42],fov=38) if crowd else
            dict(eye=[2.12,2.47,7.75],target=[0,1.85,0],fov=36)))
    else:
        operation="profile.measure"
        args.update(seconds=4 if kind=="cold" else seconds,warm=kind=="warm")
        if target!="ensemble":
            args.update(start="enter" if target=="demo" else "begin",
                        actions=[dict(at=t,key=key) for t,key in route])
    dest.mkdir(parents=True,exist_ok=False)
    inputs=dict(operation=operation,args=args)
    (dest/"request.json").write_text(json.dumps(inputs,indent=2)+"\n")
    subprocess.run(["node",str(KIT/"measure.mjs"),demo["dist"],str(dest)],check=True,
                   text=True,input=json.dumps(inputs),timeout=seconds+180)
    report=json.loads((dest/"report.json").read_text())
    assert report["build"]==demo["build"]
    short=dict(project=target,profile=mode,kind=kind,build=report["build"],
               result=report["verdict"],reason=report.get("reason"),metrics=report.get("metrics"),
               checks=report.get("checks"),browser=report.get("browser"),machine=report.get("platform"),
               adapter=report.get("adapter"),raw=str((dest/"report.json").relative_to(source.parent)))
    print(target,mode,kind,short["result"],short["reason"] or short["metrics"],flush=True)
    return short


def run(base,subjects,modes,samples,seconds,kinds):
    for subject in subjects:
        for mode in modes:
            out=base/"performance"/subject/mode
            results=[]
            for trial_index in range(samples):
                for kind in kinds:
                    if kind=="gi" and trial_index:
                        continue
                    part=out/f"{kind}-{trial_index+1}"
                    results.append(trial(base/(subject+".json"),part,mode,kind,seconds))
                    (out/"summary.json").write_text(json.dumps(results,indent=2)+"\n")


if __name__=="__main__":
    flags=ArgumentParser(description=__doc__)
    flags.add_argument("folder",type=Path)
    flags.add_argument("--subjects",nargs="+",choices=(*PROJECTS,"ensemble"),default=PROJECTS)
    flags.add_argument("--profiles",nargs="+",choices=MODES,default=MODES)
    flags.add_argument("--kinds",nargs="+",choices=("cold","warm","gi"),default=["cold","warm","gi"])
    flags.add_argument("--extended",action="store_true")
    ns=flags.parse_args()
    run(ns.folder.resolve(),ns.subjects,ns.profiles,5 if ns.extended else 1,60 if ns.extended else 8,ns.kinds)
