"""Compare root snapshots for identical 240-actor workloads."""
import argparse
import hashlib
import json
import math
import tempfile
from pathlib import Path
from engine_fixture import Project, ROOT

IDS=[f"pawn{i:03d}" for i in range(240)]
TICKS=48
VM=("enterMs","marshalMs","invokeMs","detachMs","leaveMs")


def sha(value):
    return hashlib.sha256(value).hexdigest()


def author(p, view, moving):
    rev=p.call("session.attach")["revision"]
    sdk={"version":1}
    if view is not None:
        sdk["actorView"]=view
    source="const ids="+json.dumps(IDS)+"\n"+"""
function step(f) {
  return f.span("logic", () => {
    const actors={}
    WORK
    return {actors,state:{tick:f.tick}}
  })
}
return {step}
""".replace("WORK","""
    const z=f.actors.pawn000.translation[2]+.03125
    for(let i=0;i<ids.length;++i){
      actors[ids[i]]={translation:[i%20-10,1,z-Math.floor(i/20)]}
    }
""" if moving=="leader" else """
    for(const id of ids){
      const x=f.actors[id].translation
      actors[id]={translation:[x[0],x[1],x[2]+.03125]}
    }
""" if moving else "")
    ops=[
        dict(op="game.set",field="play",value=dict(state={},sdk=sdk)),
        dict(op="script.set",id="game",source=source),
        dict(op="terrain.configure",value=dict(form="flat",water="dry")),
    ]
    for i,name in enumerate(IDS):
        ops.append(dict(op="create",id=name,at=[i%20-10,1,1-i//20],
                        components={"Driver":{},"Visual":dict(kind="sphere",size=[.5,.5,.5])}))
    for i in range(0,len(ops),60):
        rev=p.call("scene.patch",base=rev,ops=ops[i:i+60],requestKey=f"create-{i}")["revision"]
    return rev


def summary(values):
    data=sorted(values)
    assert len(data)==TICKS and all(math.isfinite(x) and x>=0 for x in data)
    return {k:data[math.ceil(q*TICKS)-1] for k,q in [("p50",.50),("p95",.95)]}


def timings(rows, heap):
    marks=[x["value"] for x in rows if x["kind"]=="span" and x["name"]=="logic"]
    calls=[x["costs"] for x in rows if x["kind"]=="module" and x["module"]=="world"]
    assert len(calls)==len(marks)==TICKS,(len(calls),len(marks))
    assert all(("heapBeforeBytes" in c)==heap for c in calls)
    assert all(sum(c["vm"].values())<=c["dispatchMs"]+.001 for c in calls)
    result={key:summary([c["vm"][key] for c in calls]) for key in VM}
    for key in ("hostPrepareMs","dispatchMs","inputBytes"):
        result[key]=summary([c[key] for c in calls])
    result["logicMs"]=summary(marks)
    result["totalInputBytes"]=sum(c["inputBytes"] for c in calls)
    return result


def trial(args, view, moving):
    with tempfile.TemporaryDirectory(prefix="views-") as folder:
        p=Project(args,Path(folder))
        rev=author(p,view,moving)
        run=p.call("run.start",revision=rev,requestKey="start")["run"]
        final=p.call("run.step",run=run,expectedTick=0,ticks=TICKS,requestKey="advance")
        record=p.call("run.recording",run=run)["recording"]
        profile=p.call("run.profile",run=run,center=24,radius=24,limit=512)
        assert final["tick"]==TICKS and profile["digest"]==record["digest"]==final["digest"]
        row,=profile["rows"]
        assert row["module"]=="world" and row["invocations"]==TICKS
        native=timings(profile["telemetry"]["rows"],True)
        assert row["inputBytes"]==native["totalInputBytes"]
        assert row["vmTotals"].keys()==set(VM)
        state=p.mcp("play.inspect",run=run)["state"]
        assert state["tick"]==TICKS
        page=p.call("play.actors",run=run,fields=["translation"],limit=250)
        positions={v["id"]:v["translation"] for v in page["rows"]}
        expected={v:[i%20-10,1,1-i//20+(1.5 if moving else 0)] for i,v in enumerate(IDS)}
        assert positions==expected,(len(positions),list(positions.items())[:1])
        report=dict(actorView=view,moving=moving,digest=record["digest"],
                    positions=sha(json.dumps(positions,sort_keys=True).encode()),native=native)
        if args.client:
            p.export(rev)
            ledger=p.temp/"record.json"
            ledger.write_text(json.dumps(record))
            runtime=json.loads(p.node("instrumentation.mjs",p.base,ledger,
                                      "browser" if args.browser else "node","views").splitlines()[-1])
            assert runtime["digest"]==report["digest"]
            report.update(build=p.build,wasm=runtime["wasm"],player=runtime["runtime"],
                          playerTimings=timings(runtime["marks"],False))
            assert report["playerTimings"]["totalInputBytes"]==native["totalInputBytes"]
        return report


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    parser.add_argument("--client",type=Path)
    parser.add_argument("--trace",type=Path,default=ROOT/"target/debug/examples/trace")
    parser.add_argument("--browser",action="store_true")
    parser.add_argument("--out",type=Path,required=True)
    args=parser.parse_args()
    if args.browser and not args.client:
        parser.error("--browser needs --client")
    args.out.parent.mkdir(parents=True,exist_ok=True)
    report=dict(host=sha(args.engine.read_bytes()),ticks=TICKS,actors=len(IDS),cases={})
    poses=dict(fields=["translation"],components=[])
    for group,moving,control,view in [
        ("stationary",False,None,"none"),
        ("moving",True,None,poses),
        ("leader","leader",poses,dict(**poses,ids=[IDS[0]])),
    ]:
        results={}
        for name,select in [("full",control),("projected",view)]:
            print(group,name,flush=True)
            result=trial(args,select,moving)
            print(result["native"]["totalInputBytes"],result["native"]["dispatchMs"],flush=True)
            results[name]=result
        full,light=results["full"],results["projected"]
        assert full["positions"]==light["positions"]
        assert light["native"]["totalInputBytes"]<full["native"]["totalInputBytes"]*(.5 if moving else .02)
        if group=="leader":
            assert full["positions"]==report["cases"]["moving"]["full"]["positions"]
            assert light["native"]["totalInputBytes"]*20<full["native"]["totalInputBytes"]
        report["cases"][group]=results
        args.out.write_text(json.dumps(report,indent=2)+"\n")


if __name__=="__main__":
    main()
