"""Exercise named events on a public package install and offline player."""
import argparse
from pathlib import Path
import json
import subprocess
from adaptive import observe
from project import Project, PLUGIN, write


def verify(p):
    args=dict(preset="cooling-sparks")
    docs=p.cook("describe",dict(topic="emitters"))["report"]["details"]
    assert docs["events"]["module"]["version"]==1
    plan=p.cook("report",dict(args,seconds=.4,seed=3),save="headless")["report"]
    assert plan["planVersion"]==4
    spec=plan["emitters"][0]["moduleEvents"][0]
    result=plan["measurement"]
    sample=result["moduleEvents"]["samples"][0]
    assert (sample["name"],sample["emittedTick"],sample["count"])==(spec["key"],17,2)
    assert result["emitters"]["sparks"]["firstChildTick"]==18
    query=p.cook("inspect",dict(args,events=2))["report"]["query"]["extensionQueries"]
    assert [x["args"]["index"] for x in query if x["method"]=="queuedEvent"]==[0,1]
    history=observe(p,"module-events",(1,16,17,18,19,20,21,22,23))
    a,b,c,d,e,f=history
    assert [row["tick"] for row in history]==[17,18,19,20,21,22]
    assert [row["groups"] for row in history]==[1,1,0,0,0,0]
    assert a["ordinal"]==b["ordinal"]==1 and a["emittedTick"]==b["emittedTick"]==17
    assert a["live"]==b["live"]==f["live"]==0
    assert sample["parent"]==a["parent"]==b["parent"]==c["parent"]
    assert a["heat"]==b["heat"]==c["glow"]==.5
    assert a["position"]==b["position"]==c["origin"]
    assert abs(c["width"]-.02)<1e-6 and abs(d["width"]-.04)<1e-6
    for row in (c,d,e):
        assert row["born"]==19 and row["live"]==row["delivered"]==2
    assert f["delivered"]==2
    c=p.client
    play=dict(tick=1,method="play",args=dict(request=1,seed=3))
    calls=[play,play,
           dict(tick=18,method="queuedEvent",args=dict(index=0)),
           dict(tick=19,method="particle",args=dict(emitter=sample["target"],index=0))]
    run=c("plugin.run",id="vfx",case=dict(ticks=19,calls=calls))["report"]
    assert [x["result"]["status"] for x in run["methods"][:2]]==[1,2]
    event=run["methods"][2]
    child=run["methods"][3]["result"]
    assert event["result"]["groups"]==1
    for name in sample:
        assert sample[name]==event["result"][name],name
    assert child["born"]==18 and child["parent"]==event["result"]["parent"]
    assert child["attributes"]==[0,0,.5,0]
    write(p.out/"guest.json",run)
    subprocess.run(["node",PLUGIN/"tests/module_events.mjs",p.out],check=True)
    print("Event",spec["name"],"held through pause and delivered once at tick 19")


def pressure(p):
    """Separate queue loss from emitter pool loss on one crossing."""
    effect=json.loads((PLUGIN/"presets/cooling-sparks.json").read_bytes())
    source=effect["emitters"][0]
    source["capacity"]=257
    source["spawn"]={"bursts":[{"time":0,"count":257}]}
    source["events"][0]["threshold"]=.96875
    cfg=p.cook("report",dict(effect=effect,seconds=.05),save="headless")
    events=cfg["report"]["measurement"]["moduleEvents"]
    assert events["admittedGroups"]==256 and events["truncated"] and len(events["samples"])==16
    p.bind(cfg)
    target=cfg["report"]["emitters"][1]["key"]
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=3)),
           dict(tick=3,method="queuedEvent",args=dict(index=255)),
           dict(tick=4,method="stats",args=dict(emitter=target))]
    run=p.client("plugin.run",id="vfx",case=dict(ticks=4,calls=calls))["report"]
    row,stats=[x["result"] for x in run["methods"][1:]]
    assert row["groups"]==256 and row["status"]==1 and row["count"]==2
    assert (stats["queueDropped"],stats["delivered"],stats["admitted"],stats["dropped"])==(2,512,48,464)
    fuel=max(x["postPhysics"]["fuel"] for x in run["hooks"])
    assert len(run["hooks"])==4 and fuel<4000000
    write(p.out/"guest.json",run)
    print("Queue and pool pressure",fuel,"peak post-physics fuel")


def wide(p):
    """Reuse one custom program for every possible source subscription."""
    effect=json.loads((PLUGIN/"presets/cooling-sparks.json").read_bytes())
    source,sparks=effect["emitters"]
    source["capacity"]=2
    source["spawn"]={"bursts":[{"time":0,"count":1}]}
    event=source["events"][0]
    source["events"]=[dict(event,name=f"sig{i}",threshold=.96875,count=1) for i in range(8)]
    effect["emitters"]=[dict(source,id=f"ember{i}") for i in range(15)]+[sparks]
    p.bind(p.cook("create",dict(effect=effect),save="wide"))
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=3)),
           dict(tick=2,method="queuedEvent",args=dict(index=0)),
           dict(tick=3,method="queuedEvent",args=dict(index=119))]
    run=p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=calls))["report"]
    absent,last=[x["result"] for x in run["methods"][1:]]
    assert (absent["status"],absent["groups"])==(5,0)
    assert (last["groups"],last["ordinal"],last["kind"])==(120,120,4)
    fuel=[x["cost"]["fuel"] for x in run["methods"]]
    assert fuel[0]<650000 and max(fuel[1:])<350000
    write(p.out/"guest.json",run)
    print("120 subscriptions, play and two query fuel samples",fuel)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("engine",type=Path,nargs="?")
    parser.add_argument("--pressure",action="store_true")
    args=parser.parse_args()
    verify(Project(args.package,args.out,args.engine))
    if args.pressure:
        pressure(Project(args.package,args.out/"pressure",args.engine))
        wide(Project(args.package,args.out/"wide",args.engine))
