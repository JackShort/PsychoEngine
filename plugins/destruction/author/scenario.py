"""Fixed-input release experiments built from names in a prepared collection."""
import json
from collections import defaultdict
from bind import binding
from library import write
from publish import publish
from telemetry import collect,seal
from session import AUTHOR,gb,world,start,stop,bodies,verify_owners,route
from solid import check,tag,digest

COMMANDS={"detach","anchor","connect","restore","apply","impulse","cue","cancel","retire"}


def schedule(asset,cfg,scene):
    limit=scene.get("ticks")
    check(type(limit) is int and 2<=limit<=600,"trial.ticks","ticks","Choose 2 to 600 ticks")
    allowed={"ticks","eye","focus","fov","floor","commands","observe","captures","gravity"}
    check(not set(scene)-allowed,"trial.options","scenario","Unknown option",unknown=sorted(set(scene)-allowed))
    commands=scene.get("commands",[])
    check(len(commands)<=64,"trial.calls","commands","Use at most 64 requests per trial")
    controller=cfg["controller"]
    table=dict(group=controller["groups"],bond=controller["bonds"],
               part={k:v["key"] for k,v in asset["parts"].items()})
    cues={k for k in cfg["records"][controller["target"]].get("Debris",{}).get("materials",[]) if k}
    calls=defaultdict(list)
    for index,row in enumerate(commands):
        entry=dict(row)
        tick=entry.pop("tick")
        method=entry.pop("method")
        check(type(tick) is int and 0<tick<limit,"trial.time",index,
              "Commands must precede the last tick so each receipt can be observed")
        check(method in COMMANDS,"trial.operation",method,"Choose a public Destruction operation")
        check(not {"target","revision"}.intersection(entry),"trial.envelope",index,
              "This trial owns the target and revision")
        for field,mapping in table.items():
            if field in entry and isinstance(entry[field],str):
                key=entry[field]
                check(key in mapping,"trial.reference",key,"Unknown "+field+" identifier")
                entry[field]=mapping[key]
        if isinstance(entry.get("material"),str):
            entry["material"]=tag(entry["material"])
            if method=="cue":
                check(entry["material"] in cues,"trial.material",index,"No matching emitter")
        entry.setdefault("request",index+1)
        calls[tick].append(["request"+str(index+1),method,entry])
    return calls
def simulate(p,asset,job,scene,*,options=None,materials=None,film=False):
    cfg=binding(asset,shape_call=p.call,**(options or {}))
    check(not cfg["controller"]["support"],"trial.support",asset["id"],
          "Use a project with the named moving support or a self-contained trial")
    calls=schedule(asset,cfg,scene)
    ticks=scene["ticks"]
    shots=sorted(set(scene.get("captures",[1,ticks])))
    observations=sorted(set([1,ticks,*shots,*scene.get("observe",[])]))
    check(all(type(n) is int and 1<=n<=ticks for n in observations),"trial.capture","observe",
          "Choose visible ticks inside the trial")
    job.mkdir(exist_ok=False,parents=True)
    pub=publish(p,asset,cfg["publication"],materials=materials)
    script="const schedule="+json.dumps(calls,separators=(",",":"))+"\n"+(AUTHOR/"trial.psy").read_text()
    settings={k:v for k,v in scene.items() if k in ("eye","focus","fov")}
    if "gravity" in scene:
        settings["play"]=dict(physics=dict(gravity=scene["gravity"]))
    if cfg["controller"].get("motion")=="query":
        settings.setdefault("play",{})["sdk"]=dict(version=1,actorView="none")
    floor=""
    if scene.get("floor",False):
        floor='shape("foundation",[0,-.1,0],{kind:"box",size:[12,.2,12],color:"#76614b"},{Body:staticBox([12,.2,12])})'
    rev=world(p,cfg,script,extras=floor,options=settings,visuals=pub["visuals"],
              state=dict(receipts={}))
    write(job/"publication.json",pub)
    write(job/"binding.json",cfg)
    write(job/"scenario.json",scene)
    write(job/"collection.json",asset)
    run=start(p,rev,None if film else job)
    if film:
        from cache import record,bake
        tape=record(p,asset,cfg,run,revision=rev,end=ticks)
        stop(p,run,ticks)
        cut=bake(p,asset,cfg,tape,job,materials=materials)
        return dict(cache=tape["integrity"],build=cut["receipt"]["build"],ticks=ticks,
                    transitions=tape["transitions"],events=tape["events"])
    trial=dict(events=[],samples=[])
    rows=[]
    for row in collect(p,run,cfg["controller"]["target"],observations,trial):
        actual=bodies(p,run)
        owners=verify_owners(cfg,actual)
        row.update(owners=owners,motion={id:actual[id] for id in owners})
        rows.append(row)
    elapsed=p.call("run.profile",run=run,center=ticks//2,radius=min(120,(ticks+1)//2))
    stop(p,run,ticks)
    gb.write(job/"profile.json",elapsed)
    receipt=route(p,job,rev,rows,dict(ids=list(cfg["actors"]),captures=shots))
    trace=seal(job,trial,elapsed,receipt,asset["hash"])
    state=rows[-1]["state"]
    return dict(asset=asset["hash"],revision=rev,build=p.build,ticks=ticks,checkpoints=len(rows),
                digest=rows[-1]["digest"],lock=receipt["lock"],receipts=state["receipts"],
                events=trial["events"],owners=rows[-1]["owners"],trace=trace["integrity"])
