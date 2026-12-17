"""Prepare two sealed inputs, then swap and roll back on a control attachment.

    python3 -B tests/live_input.py prepare PACKAGE OUT [ENGINE]
    python3 -B tests/live_input.py live PACKAGE OUT [ENGINE]

The first command never opens a browser. Reuse the same OUT, SDK and package.
"""
import argparse
import copy
import json
from pathlib import Path
from project import Project, build, key, with_libraries, write


AUTHOR = """// @use scene
field("play.sdk",{version:1,actorView:"none"})
field("play.state",{handle:0,cooling:ctx.input.cooling})
field("play.extensionRequirements",{vfx:{abi:2,input:true,methods:{
  play:"command",set:"command",inspect:"query",value:"query",stats:"query",lightStats:"query",queuedEvent:"query"
}}})
setting("Transform","translation",[0,1.2,3.4])
setting("Camera","target",[0,.9,0])
shape("stone",[0,-.1,0],{kind:"box",size:[6,.2,4],color:"#29323d",bevel:.02})
ops.push({op:"terrain.configure",value:{form:"void",water:"dry"}},
         {op:"script.set",id:"game",source:ctx.input.gameplay})
return await call("scene.patch",{ops,base:ctx.revision,requestKey:ctx.task+"/stage"})
"""

GAME = """return {step(f){
  const m=f.extension("vfx").methods
  if(f.tick===1)m.play("ignition",{request:1,seed:3,position:[0,0,0],owner:null})
  if(f.results.ignition){
    if(f.results.ignition.status!==1)throw Error("start failed")
    f.state.handle=f.results.ignition.handle
    m.set("setCooling",{handle:f.state.handle,param:f.state.cooling,value:[1.875,0,0,0]})
  }
  if(f.results.setCooling&&f.results.setCooling.status!==1)throw Error("control failed")
}}"""


def effects(package):
    a=json.loads((package/"presets/cooling-sparks.json").read_bytes())
    # The live control differs from either plan's default.
    a["params"]["cooling"]["default"]=.75
    a["emitters"][0]["render"].append(dict(type="light",transport="native",
        radius=2,lumens=125,priority=11,scattering=.2))
    b=copy.deepcopy(a)
    source,sparks=b["emitters"]
    source["capacity"]=48
    source["spawn"]["rate"]=24
    source["events"][0]["count"]=3
    source["render"][-1].update(lumens=375,priority=31)
    sparks["capacity"]=96
    wisps=copy.deepcopy(sparks)
    wisps.update(id="wisps",capacity=48)
    wisps["init"].update(velocity=[0,1.2,0],tint=[.15,.35,1,1])
    b["emitters"].append(wisps)
    source["events"].append(dict(source["events"][0],name="scattered",threshold=.75,
                                 emit="wisps",count=1))
    return a,b


def queries(p,effect,handle):
    args=dict(effect=effect,handle=handle,parameters=["cooling"],events=1)
    return p.cook("inspect",args)["report"]["query"]


def sparse(p,run,bid,effect,tick):
    args=dict(effect=effect,handle=999,parameters=["cooling"],particles=2,events=1)
    batch=p.cook("inspect",args)["report"]["query"]["extensionQueries"]
    raw=p.client("play.inspect",run=run,extensionQueries=batch)["extensionQueries"]
    assert all(q["tick"]==q["value"]["tick"]==tick for q in raw["rows"])
    # Use the logical-only tile adapter. No renderer or readback is supplied.
    tile=dict(build=bid,tick=tick,frame=1,extensionQueries=raw)
    def profile():
        return p.cook("profile",dict(effect=effect,observation=tile))["report"]["diagnostics"]
    sample=profile()
    cpu=sample["observed"]
    assert cpu["instances"][0]["value"]["status"]==3
    assert cpu["parameters"]["cooling"]["value"]["status"]==3
    assert {q["value"]["status"] for q in cpu["particles"]}=={1,5}
    assert cpu["emitters"]["embers"]["live"]>0 and cpu["emitters"]["sparks"]["live"]==0
    assert "unavailable" in sample["counters"]
    write(p.out/("sparse-"+bid+".json"),dict(query=raw,profile=sample))
    missing=next(q for q in raw["rows"] if q["method"]=="particle" and q["value"]["status"]==5)
    missing["value"]["tick"]-=1
    try:
        profile()
    except RuntimeError as exc:
        assert "expected committed guest queries" in str(exc)
    else:
        raise AssertionError("Stale missing sample was accepted")


def native(p,bid,effect):
    c=p.client
    run=c("run.start",build=bid,seat=0,requestKey=key())["run"]
    tick=0
    try:
        tick=c("run.step",run=run,ticks=4,expectedTick=0,requestKey=key())["tick"]
        sparse(p,run,bid,effect,tick)
        tick=c("run.step",run=run,ticks=20,expectedTick=tick,requestKey=key())["tick"]
        assert tick==24
        handle=c("play.inspect",run=run)["state"]["handle"]
        batch=queries(p,effect,handle)["extensionQueries"]
        result=c("play.inspect",run=run,extensionQueries=batch)["extensionQueries"]
        assert result["tick"]==tick
        rows=result["rows"]
        assert all(x["value"]["status"]==1 for x in rows if x["method"]!="queuedEvent")
        assert next(x for x in rows if x["method"]=="value")["value"]["value"][0]==1.875
        live=[x["value"]["live"] for x in rows if x["method"]=="stats"]
        assert len(live)==len(effect["emitters"]) and min(live)>0,live
        print("Native",bid,"tick",tick,"live",live,flush=True)
        return dict(handle=handle,query=result)
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())


def migration_result(data,review,tick):
    assert data["review"]==review["review"]
    result=data["result"]
    assert result["tick"]==tick and result["status"]==1
    assert result["keptInstances"]==result["keptParameters"]==1
    assert result["clearedParticles"]>0
    return result


def native_epochs(p,pair):
    """Compare a running native simulation with both fresh starts."""
    c=p.client
    a,b=pair["games"]
    run=c("run.start",revision=a["revision"],seat=0,requestKey=key())["run"]
    tick=0
    history=[]
    try:
        for phase,game in (("original",a),("forward",b),("reverse",a)):
            if phase!="original":
                review=pair[phase]
                reply=c("run.reload",run=run,expectedTick=tick,revision=game["revision"],
                    pluginInput=review["review"]["change"],requestKey=key())
                write(p.out/("native-"+phase+".json"),reply)
                result=migration_result(reply["pluginInput"],review,tick)
                prior=history[-1]["rows"]
                assert result["clearedParticles"]==sum(r["value"]["live"] for r in prior if r["method"]=="stats")
                event=next(r["value"] for r in prior if r["method"]=="queuedEvent")
                assert result["clearedGroups"]==event["groups"]
            tick=c("run.step",run=run,ticks=24,expectedTick=tick,requestKey=key())["tick"]
            batch=queries(p,game["effect"],a["native"]["handle"])["extensionQueries"]
            sample=c("play.inspect",run=run,extensionQueries=batch)["extensionQueries"]
            history.append(sample)
            def signature(query):
                fields={"inspect":["ageTicks","live"],"value":["value","target"],
                        "stats":["live","delivered","queueDropped","dropped"],
                        "queuedEvent":["groups"],"lightStats":["submitted","suppressed"]}
                return [(r["method"],r["args"],[r["value"][k] for k in fields[r["method"]]])
                        for r in query["rows"]]
            assert signature(sample)==signature(game["native"]["query"])
            print("Native",phase,"matched fresh start at tick",tick,flush=True)
        write(p.out/"native-epochs.json",history)
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())


def prepare(p):
    c=p.client
    games=[]
    previous=None
    for label,effect in zip(("a","b"),effects(p.package)):
        made=p.cook("create",dict(effect=effect),save=label+"-plan")
        info=made["report"]
        assert info["planVersion"]==4
        p.bind(made,expected=previous)
        if previous is None:
            program=p.out/"author.psy"
            program.write_text(AUTHOR)
            control=next(e["key"] for e in info["parameters"] if e["id"]=="cooling")
            p.rev=c("script.run",source=with_libraries(program),requestKey=key(),
                    input=dict(gameplay=GAME,cooling=control))["result"]["revision"]
        previous=info["digest"]
        sealed=build(c,p.path,p.rev,c("plugin.inspect"))
        record=dict(label=label,effect=effect,compiled=previous,**sealed)
        record["native"]=native(p,sealed["build"],effect)
        games.append(write(p.out/(label+".json"),record))
    first,second=games
    assert first["playerSha256"]==second["playerSha256"]
    assert first["native"]["handle"]==second["native"]["handle"]
    pair=dict(release=p.release,games=games)
    for label,left,right in (("forward",first,second),("reverse",second,first)):
        review=c("plugin.preflight",id="vfx",fromBuild=left["build"],build=right["build"])
        write(p.out/(label+"-preflight.json"),review)
        assert review["compatible"] and not review["issues"],review
        assert review["review"]["strategy"]=="migrate" and review["review"]["method"]=="reconfigure"
        pair[label]=review
    assert pair["forward"]["review"]["target"]==pair["reverse"]["review"]["change"]["expected"]
    native_epochs(p,pair)
    write(p.out/"pair.json",pair)
    print("Prepared",first["build"],second["build"],flush=True)

def live(p):
    c=p.client
    pair=json.loads((p.out/"pair.json").read_bytes())
    assert pair["release"]==p.release
    a,b=pair["games"]
    handle=a["native"]["handle"]
    query={g["label"]:queries(p,g["effect"],handle) for g in (a,b)}
    def act(op,**args):
        return c("runtime."+op,requestKey=key(),**args)
    instance=act("open",build=a["build"],controls=True,width=640,height=360)["instance"]
    proof=dict(instance=instance,release=p.release,observations=[],swaps=[],refusals=[])
    def save():
        write(p.out/"live-input.json",proof)
    try:
        reader=act("attach",instance=instance)["attachment"]
        control=act("attach",instance=instance,access="control")["attachment"]
        act("input",attachment=control,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=600)])
        def inspect(label,game,after=0):
            for _ in range(32):
                state=c("runtime.query",attachment=reader,parts=["gameplay"])
                if state["stamp"]["tick"]>=after+24:
                    break
                act("input",attachment=control,actions=[dict(type="wait",ms=160)])
            else:
                raise AssertionError("Waiting for effect playback at "+label)
            seen=c("runtime.query",attachment=reader,**query[game["label"]])
            write(p.out/(label+"-view.json"),seen)
            stamp=seen["stamp"]
            tick=stamp["tick"]
            assert seen["instance"]==instance and seen["gameplay"]["state"]["handle"]==handle
            # Before the first publication the base build is authoritative.
            active=stamp["inputBuild"] if after else stamp.get("inputBuild",seen["build"])
            assert active==game["build"],stamp
            if after:
                assert stamp["inputRevision"]==game["revision"]
            observation={k:seen[k] for k in ("stamp","instance","build","revision","extensionQueries","gpuRanges")}
            observation["renderer"]=dict(extensions=seen["renderer"]["extensions"])
            args=dict(effect=game["effect"],observation=observation,requestedTick=tick)
            report=p.cook("profile",args)["report"]["diagnostics"]
            write(p.out/(label+"-profile.json"),report)
            cpu=report["observed"]
            gpu=report["counters"]["total"]
            power=cpu["parameters"]["cooling"]["value"]
            assert power["value"][0]==power["target"][0]==1.875
            assert report["exact"] and report["frame"]==gpu["frame"]==stamp["gpuFrame"]
            assert tick==gpu["tick"] and gpu["unsupported"]==0
            assert cpu["instances"][0]["value"]["ageTicks"]==tick-after
            names=[e["id"] for e in game["effect"]["emitters"]]
            counts={name:cpu["emitters"][name]["live"] for name in names}
            assert min(counts.values())>0 and sum(counts.values())==gpu["live"]
            assert all(counts[k]==report["counters"]["emitters"][k]["live"] for k in names)
            packages=seen["renderer"]["extensions"]["packages"]
            package=next(item for item in packages if item["id"]=="vfx")
            assert report["build"]==a["build"] and report["revision"]==a["revision"]
            assert report["inputBuild"]==active and report["inputRevision"]==game["revision"]
            assert report["inputDigest"]==package["inputDigest"]
            assert report["inputResetTick"]==package["inputResetTick"]
            seal=pair["forward" if game["label"]=="b" else "reverse"]["review"]
            assert package["inputDigest"]==seal["target"]
            if after:
                assert after<=package["inputResetTick"]<=tick
            sizes={stream["id"]:stream["used"] for stream in package["channels"]}
            assert sizes==dict(particles=gpu["live"]*64,extras=gpu["live"]*16,veils=0,display=0,sight=0)
            assert all(stream["publishedTick"]==tick for stream in package["channels"])
            lamps=seen["renderer"]["pluginLights"]
            rows=[v for v in lamps["rows"] if v["plugin"]=="vfx"]
            assert len(rows)==cpu["nativeLights"]["submitted"]>0
            priority=game["effect"]["emitters"][0]["render"][-1]["priority"]
            assert all(v["priority"]==priority for v in rows)
            assert all(v["publishedTick"]==tick for v in lamps["sources"] if v["plugin"]=="vfx")
            assert len(report["graph"]["passes"])>=10
            # Verify the installed agent example against a new observed frame.
            probe=(p.package/"examples/probe-live.psy").read_text()
            cfg=dict(attachment=reader,document=game["effect"]["id"],handle=handle,
                     inputRevision=game["revision"],parameters=["cooling"])
            checked=c("script.run",source=probe,input=cfg,requestKey=key())["result"]
            write(p.out/(label+"-probe.json"),checked)
            assert checked["document"]==game["effect"]["id"]
            assert checked["source"]==game["compiled"]
            assert checked["profile"]["inputBuild"]==active
            assert checked["profile"]["inputRevision"]==game["revision"]
            assert checked["profile"]["inputDigest"]==package["inputDigest"]
            observed=checked["explanation"]
            assert observed["tick"]==checked["profile"]["tick"] and observed["frame"]==checked["profile"]["frame"]
            assert observed["available"]["guest"] and observed["available"]["gpuCounters"]
            proof["observations"].append(dict(label=label,tick=tick,gpuFrame=gpu["frame"],
                inputBuild=active,inputDigest=package["inputDigest"],inputResetTick=package["inputResetTick"],
                counts=counts,channelBytes=sizes,lights=len(rows),priority=priority,
                handle=handle,cooling=power["value"][0]))
            save()
            print("Live",label,tick,counts,len(rows),"lamps at priority",priority,flush=True)

        def replace(args,review):
            request=dict(args,attachment=control,requestKey=key())
            answer=c("plugin.swap",**request)
            proof["swaps"].append(answer)
            save()
            assert answer==c("plugin.swap",**request)
            assert answer["receipt"]["key"]==c.prefix+request["requestKey"]
            receipt=answer["epoch"]
            assert answer["instance"]==instance and answer["tick"]==receipt["tick"]
            assert receipt["before"]!=receipt["after"] and receipt["from"]==review["fromRevision"]
            assert receipt["to"]==review["inputRevision"]
            migration_result(receipt["input"],review,answer["tick"])
            assert answer["inputBuild"]==args["build"] and answer["previousInputBuild"]==args["fromBuild"]
            assert answer["inputRevision"]==review["inputRevision"] and answer["audit"]>0
            assert answer["rollback"]==dict(id="vfx",fromBuild=args["build"],build=args["fromBuild"])
            assert answer["gpu"]["id"]=="vfx" and answer["gpu"]["newBindings"]>0
            return answer

        inspect("original",a)
        args=dict(id="vfx",fromBuild=a["build"],build=b["build"])
        def reject(reason,**extra):
            req=dict(dict(args,attachment=control,requestKey=key()),**extra)
            try:
                c("plugin.swap",**req)
            except RuntimeError as exc:
                assert reason.lower() in str(exc).lower(),str(exc)
            else:
                raise AssertionError("Expected refusal for "+reason)
            proof["refusals"].append(reason)
            save()
        reject("control attachment",attachment=reader)
        reject("tick mismatch",expectedTick=0)
        changed=replace(args,pair["forward"])
        reject("active input build changed")
        inspect("changed",b,changed["tick"])
        restored=replace(changed["rollback"],pair["reverse"])
        inspect("restored",a,restored["tick"])
    finally:
        act("close",instance=instance)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command",choices=["prepare","live"])
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("engine",nargs="?",type=Path)
    args=parser.parse_args()
    (prepare if args.command=="prepare" else live)(Project(args.package,args.out,args.engine))
