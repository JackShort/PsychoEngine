"""Run the installed impact recipe, replay all children, and compare WebGPU captures."""
from pathlib import Path
import argparse
import copy
import json

from birth import save_image, script, workflow
from project import Project, write


def design(p):
    return json.loads((p.out/"design.json").read_bytes())


def prepare(p):
    source=workflow(p,"impact","impact.psy")
    d=script(p,source,{})
    write(p.out/"design.json",d)
    assert d["revision"]==p.rev and d["programs"]["requiresEvent"]
    assert d["parameters"][0]["changes"]["affects"]=="new"
    assert d["programs"]["steps"][0]["stage"]=="particleEvent"
    assert d["programs"]["routes"][0]["count"]==8
    measured=d["measurement"]
    event=measured["events"]["samples"][0]
    assert measured["events"]["admittedGroups"]==1 and not measured["events"]["truncated"]
    assert event["emittedTick"]==11 and event["normal"]==[0,1,0] and event["velocity"]==[0,-6,0]
    assert measured["emitters"]["sparks"]["firstChildTick"]==12
    assert measured["emitters"]["drop"]["live"]==0
    a,b=d["trace"],d["variant"]
    assert a["trace"][0]["birthRandom"]==b["trace"][0]["birthRandom"]
    assert a["result"]["attributes"]["impact"]==6
    assert a["result"]["velocity"]!=b["result"]["velocity"]
    assert a["eventData"]==b["eventData"]
    # Recompile a different user-authored function with the same declaration.
    edited=d["effect"]["modules"][0]["source"].replace("radial*speed+n*impact","radial*speed-n*impact")
    alternate=script(p,source,dict(source=edited))
    assert alternate["digest"]!=d["digest"]
    assert alternate["trace"]["result"]["velocity"][1]<0<a["result"]["velocity"][1]
    write(p.out/"alternate.json",alternate)
    # Verify the installed tool rejects stale inputs and unsupported routes.
    probe=dict(effect=d["effect"],emitter="sparks",seed=31,ordinal=3,
               eventIndex=3,event=event,expected=d["digest"])
    refusals=[]
    for change,needle in [(dict(expected=alternate["digest"]),"stale"),
                          (dict(eventIndex=8),"eventIndex"),
                          (dict(event={**event,"count":7}),"matching"),
                          (dict(event={**event,"normal":[0,0,0]}),"normal")]:
        try:p.cook("previewBirth",{**probe,**change})
        except RuntimeError as exc:
            assert needle in str(exc),str(exc)
            refusals.append(str(exc))
        else:raise AssertionError(change)
    write(p.out/"refusals.json",refusals)
    assert p.client("session.attach")["revision"]==p.rev and not p.client("plugin.documents")["rows"]
    print("Prepared",d["digest"],"alternate",alternate["digest"],flush=True)


def pressure(p):
    effect=copy.deepcopy(design(p)["effect"])
    effect["emitters"][0]["events"][0]["count"]=256
    effect["emitters"][1]["capacity"]=256
    made=p.cook("create",dict(effect=effect))
    programs=made["report"]["emitters"][1]["spawnPrograms"]
    p.bind(made)
    # The public report retains only the first four hooks and the last
    # one, so finish on the actual delivery tick for a measured cost.
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=31)),
           dict(tick=12,method="queuedEvent",args=dict(index=0))]
    report=p.client("plugin.run",id="vfx",case=dict(ticks=12,calls=calls))["report"]
    live=report["channels"]["particles"]["used"]//64
    fuel=[row["postPhysics"]["fuel"] for row in report["hooks"]]
    assert report["hooks"][-1]["tick"]==12
    assert live==programs["maxBirthsIfAlone"] and max(fuel)<4_000_000
    reference=p.cook("report",dict(effect=effect,seed=31,seconds=12/60))["report"]
    trial=reference["measurement"]["emitters"]["sparks"]
    event=report["methods"][-1]["result"]
    sample=reference["measurement"]["events"]["samples"][0]
    assert all(event[k]==v for k,v in sample.items())
    assert event["tick"]==11 and event["groups"]==1 and event["status"]==1
    assert trial["live"]==live and trial["birthLimited"]==256-live
    # plugin.run dispatches queries just before a tick advances. Replay the
    # exact queue row and compare against a child from the next committed tick.
    child=dict(emitter=event["target"])
    calls.extend([dict(tick=13,method="stats",args=child),
                  dict(tick=13,method="particle",args=dict(**child,index=live-1))])
    again=p.client("plugin.run",id="vfx",case=dict(ticks=13,calls=calls))["report"]
    queued,stats,row=[call["result"] for call in again["methods"][-3:]]
    assert event==queued and row["born"]==12 and row["ordinal"]==live-1
    for field in ("live","birthLimited","requested","customErrors","invalidParticles","queueDropped","dropped"):
        assert stats[field]==trial[field]
    assert stats["customErrors"]==stats["invalidParticles"]==stats["queueDropped"]==stats["dropped"]==0
    replay=p.cook("previewBirth",dict(effect=effect,expected=reference["digest"],seed=31,event=event,
        emitter="sparks",eventIndex=live-1,ordinal=live-1))["report"]["birthSample"]
    for field in ("position","previous","velocity","tint"):
        assert replay["result"][field]==row[field]
    write(p.out/"pressure.json",dict(live=live,fuel=fuel,programs=programs,trial=trial,guest=report,
                                     repeated=again,replay=replay))
    print("Programmed impact",live,"of 256",fuel,flush=True)


def losses(p,effect):
    """Fill all three constraints at once. The counters use child requests."""
    source,child=effect["emitters"]
    source["shape"]["at"][1]=.25
    source["spawn"]["bursts"][0]["count"]=source["capacity"]=257
    child["capacity"]=18
    made=p.cook("report",dict(effect=effect,seconds=3/60,seed=31))
    measured=made["report"]["measurement"]
    assert measured["events"]["admittedGroups"]==256 and measured["events"]["truncated"]
    assert len(measured["events"]["samples"])==16
    p.bind(made)
    emitter=made["report"]["emitters"][1]["key"]
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=31)),
           dict(tick=3,method="queuedEvent",args=dict(index=255)),
           dict(tick=4,method="stats",args=dict(emitter=emitter))]
    run=p.client("plugin.run",id="vfx",case=dict(ticks=4,calls=calls))["report"]
    event,stats=[row["result"] for row in run["methods"][1:]]
    assert event["groups"]==256 and event["count"]==8 and event["ordinal"]==256
    for field in ("live","birthLimited","delivered","requested","queueDropped","dropped"):
        assert stats[field]==measured["emitters"]["sparks"][field]
    total=stats["live"]+stats["queueDropped"]+stats["birthLimited"]+stats["dropped"]
    assert total==257*8 and stats["delivered"]==256*8
    assert stats["queueDropped"]==8 and min(stats["birthLimited"],stats["dropped"])>0
    fuel=[row["postPhysics"]["fuel"] for row in run["hooks"]]
    assert len(fuel)==4 and max(fuel)<4_000_000
    write(p.out/"loss.json",dict(reference=made,guest=run))
    print("Losses",stats["queueDropped"],"queue",stats["birthLimited"],"credits",
          stats["dropped"],"pool",stats["live"],"live",fuel,flush=True)


def sweep(p,profile):
    measured=workflow(p,"visibility","visibility.psy")
    d=design(p)
    assert p.rev==d["revision"]
    opts=d["visibility"]
    opts["settings"]["profile"]=profile
    for label,edits in [("normal",[]),("narrow",[dict(tick=8,param="spread",value=.14)])]:
        data=script(p,measured,{**opts,"edits":edits})
        write(p.out/f"{profile}-{label}.json",data)
        assert data["revision"]==p.rev and data["source"]==d["digest"]
        assert data["profile"]["quality"]==profile and data["input"]["committed"] is False
        print(profile,label,[(s["tick"],s["live"],s["coverage"]["positiveWeight"]["pixels"])
                             for s in data["shots"]],flush=True)
    assert p.client("session.attach")["revision"]==p.rev and not p.client("plugin.documents")["rows"]


def verify(p,profile):
    d=design(p)
    event=d["measurement"]["events"]["samples"][0]
    files=[]
    traces=[]
    shots=[]
    for label,params in [("normal",{}),("narrow",dict(spread=.14))]:
        record=json.loads((p.out/f"{profile}-{label}.json").read_bytes())
        rows=record["shots"]
        shots.append(rows)
        assert [s["tick"] for s in rows]==[5,12,30]
        assert [s["live"] for s in rows]==[0,8,8]
        for s in rows:
            for part,item in [("image",s),("hits",s["coverage"])]:
                filename=f"{profile}-{label}-{s['tick']}-{part}.png"
                save_image(p,filename,item["image"],item["sha256"])
                files.append(filename)
            assert s["sha256"]==s["control"]["sha256"]
            assert s["visible"]==dict(count=s["live"],exact=True)
            assert len(s["rows"])==s["live"]
            assert sum(r["fragments"] for r in s["rows"])==s["coverage"]["positiveWeight"]["fragments"]
        for i,row in enumerate(rows[1]["queries"][1:]):
            assert row["born"]==12 and row["parent"]==event["parent"] and row["ordinal"]==i
            assert row["id"]==rows[1]["rows"][i]["id"]==rows[2]["rows"][i]["id"]
            assert row["position"]==row["previous"]==row["origin"]
            assert row["position"]!=rows[2]["queries"][1+i]["position"]
            result=p.cook("previewBirth",dict(effect=d["effect"],expected=d["digest"],params=params,
                emitter="sparks",seed=31,event=event,ordinal=row["ordinal"],eventIndex=i))["report"]["birthSample"]
            for field in ("position","previous","velocity","tint"):
                assert max(abs(x-y) for x,y in zip(result["result"][field],row[field]))<1e-5,(field,result,row)
            assert row["attributes"]==result["result"]["lanes"]==[6,0,0,0]
            traces.append(result)
    assert len(traces)==16
    assert shots[0][0]["sha256"]==shots[1][0]["sha256"]
    for a,b in zip(*shots):
        if a["tick"]>=12:
            assert a["sha256"]!=b["sha256"]
            assert a["coverage"]["positiveWeight"]["pixels"]>b["coverage"]["positiveWeight"]["pixels"]
    write(p.out/f"{profile}-verified.json",dict(files=files,traces=traces))
    print("Verified",profile,len(files),"images and",len(traces),"child traces")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode",choices=["prepare","sweep","verify","pressure"])
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("profile",choices=["standard","compact"],nargs="?",default="standard")
    args=parser.parse_args()
    p=Project(args.package,args.out)
    if args.mode=="prepare":prepare(p)
    if args.mode=="pressure":
        prepare(p)
        pressure(p)
        losses(Project(args.package,args.out/"loss"),design(p)["effect"])
    if args.mode=="sweep":
        try:sweep(p,args.profile)
        finally:p.client("render.close")
    if args.mode=="verify":verify(p,args.profile)
