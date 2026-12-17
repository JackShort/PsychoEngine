"""Verify comparable scene and camera pins, then summarize temporal sweeps."""
import argparse
import json
from pathlib import Path
from statistics import fmean

def compare(results,run_dirs):
    pinned=("width","height","compact","scale","tick","world","scenery","digest","camera","internal")
    report={"players":{},"cases":{},"means":{}}
    summary={}
    for label,path in results.items():
        cases=report["cases"]
        trial={}
        for file in sorted(path.glob("*/metrics.json")):
            v=json.loads(file.read_bytes())
            name=file.parent.name
            assert v["cut"] and len(v["stability"])==len(v["quality"])==8 and len(v["moving"])==4
            assert report["players"].setdefault(label,v["player"])==v["player"]
            pins={k:v[k] for k in pinned}
            saved=cases.setdefault(name,{"source":pins,"scores":{}})
            assert saved["source"]==pins, (name,[k for k in pins if saved["source"][k]!=pins[k]])
            saved["scores"][label]=trial[name]=v["scores"]
        if not trial:raise ValueError(f"No metrics in {path}")
        summary[label]=trial
        report["means"][label]={k:fmean([v[k] for v in trial.values()]) for k in next(iter(trial.values()))}
    assert all(set(v)==set(report["cases"]) for v in summary.values()),"cases differ"
    if run_dirs:
        controls=report["motion"]={}
        after=list(report["players"].values())[-1]
        for file in sorted(run_dirs.glob("*/result.json")):
            capture=json.loads(file.read_bytes())
            assert capture["source"]["client"]==after,"client changed"
            m=capture["method"]
            k=("compact" if m["compact"] else "standard")+("-jitter" if m["jitter"] else "-fixed")
            assert k not in controls
            assert capture["timeline"]["issues"]==[]
            assert capture["replay"]["end"]==capture["replay"]["skipped"]==capture["replay"]["digest"]
            v=controls[k]=dict(digest=capture["replay"]["end"],source=capture["source"],views={})
            for case in capture["temporal"]:
                settled=case["settled"]
                assert not settled["above"] and settled["largestRetainedGroup"]<=2
                v["views"][case["name"]]=dict(tick=case["tick"],retained=case["persistentDeparted"],
                    group=settled["largestRetainedGroup"],departed=case["series"][0]["departed"]["count"],
                    changed=settled["above"],worst=settled["worst"],blend=case["blend"])
        assert len(controls)==4 and len({c["digest"] for c in controls.values()})==1
    return report

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("output",type=Path)
    p.add_argument("results",nargs="+",metavar="LABEL=FOLDER")
    p.add_argument("--motion",type=Path)
    args=p.parse_args()
    data=compare({k:Path(v) for (k,v) in (s.split("=",1) for s in args.results)},args.motion)
    args.output.write_text(json.dumps(data,indent=2)+"\n")
    print(len(data["cases"]),data["means"])
