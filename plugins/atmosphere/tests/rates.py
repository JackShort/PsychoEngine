"""Cross-rate cinema observations with matched exposure centres."""
import argparse
import json
from pathlib import Path

from observe import Inspection


def source(session, stem, fps):
    ticks = [112,436,690] if stem=="flight" else [2,540,602,1202]
    plan = dict(version=1, title="Bank at "+str(fps), fps=[fps,1],
                sensorMm=36, aspect=[16,9], shutter=180, shots=[
        dict(id=stem+str(t), range=[i,i+1], camera="game", startTick=t-30/fps)
        for i,t in enumerate(ticks)])
    take = session.receipt["flight" if stem=="flight" else "recording"]
    if stem=="flight":
        take=take["recording"]
    return dict(recording=take, build=session.receipt["build"], sequence=plan, width=640,
                height=360, frames=list(range(len(ticks)))), ticks


def measure(session, stem, fps):
    params,ticks=source(session,stem,fps)
    stem0=stem+"-"+str(fps)
    original=json.loads((session.dest/(stem+"-replay.json")).read_text())
    primary=original["audit"]
    exposure=session.call("sequence.sample",**params)
    centers=[row["views"][0]["camera"]["takeTick"] for row in exposure["rows"]]
    assert centers==ticks==original["ticks"],(centers,ticks)
    session.write(stem0+"-camera",exposure)
    print(session.folder.name,stem,fps,centers,flush=True)
    preview=session.call("film.preview",stem0+"/contact",**params,
                         temporal=3 if fps==24 else 2,spatial=2,
                         contactSheet=dict(columns=2,width=384,labels=["frame","shot"]))
    session.write(stem0+"-preview",preview)
    sheet=session.image(stem0+"-offline",preview["artifact"])
    audit=session.call("film.replay",plan=preview["plan"],limit=0)
    assert audit["valid"] and audit["compared"]==params["recording"]["ticks"]+1
    for key in ("build","take","simulation","states","stateHash","finalState","events","eventCount"):
        assert audit[key]==primary[key],(stem,fps,key)
    assert audit["events"]==exposure["eventHash"]==preview["eventHash"]
    assert audit["stateHash"]==exposure["stateHash"]==preview["stateHash"]
    session.write(stem0+"-replay",dict(audit=audit,ticks=centers,sheetSha256=sheet))
    print(stem0,"events",audit["eventCount"],audit["events"][:12],"states",audit["compared"],flush=True)


if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("projects",nargs="+",type=Path)
    p.add_argument("--rates",nargs="+",type=int,choices=(24,60),default=[24,60])
    args=p.parse_args()
    for folder in args.projects:
        instance=Inspection(folder,"active")
        for stem in ("weather","flight"):
            for fps in args.rates:
                measure(instance,stem,fps)
