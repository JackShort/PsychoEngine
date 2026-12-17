"""Run the multi-package acceptance scene on a local, sealed public SDK."""
import argparse
import hashlib
import json
import math
import os
import subprocess
import sys
from pathlib import Path
from compose import ALL, HERE, ROOT, assemble, gb, check


def read(path):
    return json.loads(path.read_bytes())


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def require(ok,message):
    if not ok:
        raise ValueError(message)


def verify(sdk,pin):
    require(gb.accepts_launcher(sdk,gb.cli()), "ENGINE must be the selected SDK launcher")
    output=subprocess.check_output([sys.executable,"-B",sdk/"scripts/plugin-sdk.py",sdk,
                                    "--verify","--expect",pin])
    data=json.loads(output)
    require(data["sha256"]==pin,"SDK digest changed")
    return {k:data[k] for k in ("release","sha256","entries")}


def local_locks():
    with gb.sandbox() as p:
        return {name:assemble.package_inputs(p,name) for name in ALL}


def compare(route,prior):
    before=read(prior/"route.json")["checkpoints"]
    after=route["checkpoints"]
    require(len(before)==len(after) and [r["tick"] for r in before]==[r["tick"] for r in after],
            "Different checkpoint schedules")
    result=[]
    for a,b in zip(before,after):
        changed=sorted(k for k in set(a["state"])|set(b["state"])
                       if k not in a["state"] or k not in b["state"] or a["state"][k]!=b["state"][k])
        result.append(dict(tick=b["tick"],sameDigest=a["digest"]==b["digest"],
                           changedFields=changed,sameOwners=a["owners"]==b["owners"]))
    return result
def cost(profile,release):
    """Keep independent distributions. Do not add overlapping samples."""
    result={}
    for name,pkg in release["packages"].items():
        rows={}
        for phase in pkg["selected"]:
            key=f"extension.{name}.{phase}"
            m=profile["metrics"].get(key)
            if not m:
                rows[phase]=None
                continue
            require(m["unit"]=="ms" and m["count"]>0,key)
            rows[phase]={x:m[x] for x in ("count","p50","p95","max")}
        result[name]=rows
    native={key:profile["metrics"].get("cpu."+key) for key in ("tick","script","prepareInputs")}
    return dict(label="Short native replay, descriptive only",device=profile.get("device"),
                tick=profile["tick"],modules=profile["rows"],native=native,hookMs=result,
                gpuMs=None,reason="No GPU timing queries on this diagnostic route")


def graphics(out,route,mode):
    folder=out/"route"/mode
    capture=read(folder/"frames.json")
    proof=route["checkpoints"]
    require(capture["build"]==route["build"] and capture["revision"]==route["revision"],
            "Wrong browser export")
    require(capture["matched"]==len(capture["rows"])==len(proof) and
            capture["compact"]==(mode=="compact"),"Incomplete browser comparison")
    images=[]
    passes=set()
    submitted={}
    for frame,item in zip(capture["rows"],proof):
        tick=frame["tick"]
        require(item["tick"]==tick and frame["digest"]==item["digest"],f"Browser divergence {tick}")
        require(frame["gpuTick"]==tick and frame["frame"]==frame["gpuFrame"],
                "Readback refers to a different presented frame")
        passes.update(frame["resources"]["passes"])
        for key,draw in frame["resources"]["rows"].items():
            state=submitted.setdefault(key,dict(submitted=0,capacity=0))
            state["submitted"]+=draw["submitted"]*draw["vertices"]
            state["capacity"]+=draw["instances"]*draw["vertices"]
        if frame.get("image"):
            filename=f"frame-{tick}.png"
            require(frame["image"]==filename,"Unexpected capture path")
            images.append(dict(tick=tick,frame=frame["frame"],sha256=sha(folder/filename)))
    require([im["tick"] for im in images]==route["options"]["captures"],"Capture gap")
    return dict(build=capture["build"],matched=len(proof),images=images,
                executedPasses=sorted(passes),prefixVertices=submitted)


def evidence(out,sdk,browser=True,previous=None):
    route=read(out/"route/route.json")
    host=read(out/"route/host-limits.json")
    budgets=read(out/"route/reservations.json")
    native=read(out/"route/profile.json")
    history=read(out/"route/restore.json")
    installed=read(out/"catalog/catalog.json")
    charges=read(out/"catalog/charges.json")
    require(charges["matches"] and charges["revision"]==installed["head"]
            and not charges["differences"] and charges["gpu"]["bytes"]==budgets["gpuBytes"],
            "Package forecasts or installed resources drifted")
    scripts=read(out/"scripts/scripts.json")
    pier=read(out/"pier/selection.json")
    weather=read(out/"weather/summary.json")
    proofs=read(out/"coinstall.json")
    locks=local_locks()
    lock=route["lock"]
    require(set(lock)==set(ALL)==set(scripts)==set(locks),"Incomplete release set")
    require(lock==installed["lock"]==pier["lock"] and pier["build"]==route["build"]==native["build"],
            "Expected one build and release set across samples")
    tested={r["name"]:r for r in proofs}
    require(set(tested)==set(ALL) and len(tested)==len(proofs),"Missing publisher fixtures")
    catalog={}
    for name in ALL:
        package=lock[name]
        digest=package["sha256"]
        require(digest==locks[name]["sha256"]==tested[name]["sha256"]==scripts[name]["sha256"]
                ==charges["packages"][name]["release"],
                "Release changed for "+name)
        require(package["permissions"]==locks[name]["allow"][name],"Grant changed for "+name)
        require(tested[name]["tests"]>0 and tested[name]["examples"]>0,
                "No published checks for "+name)
        types=tested[name]["declarations"]
        generated=types["generated"]
        require(len(types["matched"])>=1 and types["bytes"]>0 and types["overloads"]==1 and
                all(types["files"][f]==generated==sha(ROOT/"plugins"/name/f)
                    for f in types["matched"]),
                "Stale or missing installed declaration in "+name)
        for method,sample in scripts[name]["examples"].items():
            key=sample["mcp"]
            expected=installed["examples"][name]["examples"][method]
            require(key==expected["mcp"] and expected["artifacts"]==sample["artifacts"],
                    "Transport mismatch for "+key)
            require(key not in catalog,"Duplicate tool "+key)
            catalog[key]=[name,method]
    require(catalog==installed["methods"] and installed["restored"],"Incomplete catalog")
    require(set(installed["removed"])=={k for k,v in catalog.items() if v[0]=="ocean"},
            "Catalog changed outside Ocean")
    require(host["systemFuelPerTick"]==budgets["fuel"]<=host["systemLimit"] and
            host["encodedBytes"]==budgets["encoded"]<=host["encodedLimit"],"Budget mismatch")
    by_tick={r["tick"]:r["digest"] for r in route["checkpoints"]}
    require(len(by_tick)==len(route["checkpoints"]) and by_tick[120]==native["digest"],
            "Native checkpoints changed")
    require(history["matched"] and all(by_tick[r["tick"]]==r["digest"] for r in history["matched"]),
            "Snapshot divergence")
    state=check(route["checkpoints"],ALL)
    settings=set()
    for condition in weather:
        file=condition["report"]
        require(file.endswith(".json") and Path(file).name==file,"Invalid weather filename")
        detail=read(out/"weather"/file)
        require(detail["digest"]==condition["digest"]==detail["restored"] and
                len(detail["ticks"])==27,"Weather replay divergence")
        require(set(detail["lock"])<=set(("ocean","atmosphere","vegetation","cloth")),
                "Unexpected weather guest")
        for name,item in detail["lock"].items():
            require(item["sha256"]==lock[name]["sha256"],"Weather release changed for "+name)
        settings.add(tuple(sorted(detail["lock"])))
    require(len(settings)==len(weather)==16,"Missing weather combination")
    results=dict(sdk=sdk,build=route["build"],locks=lock,methods=len(catalog),
                 declarations={k:v["declarations"] for k,v in tested.items()},
                 packageCases=sum(v["tests"] for v in tested.values()),
                 packageExamples=sum(v["examples"] for v in tested.values()),
                 weather=len(weather),route=state,checkpoints=len(by_tick),
                 restored=len(history["matched"]),lastDigest=native["digest"],
                 limits={k:v for k,v in host.items() if k!="guests"},
                 gpuCapacityBytes=budgets["gpuBytes"],graph=charges["gpu"],
                 profile=cost(native,budgets),
                 captures=None,live=None)
    if previous:
        results["comparison"]=compare(route,previous)
    if browser:
        results["captures"]={mode:graphics(out,route,mode) for mode in ("standard","compact")}
        live=read(out/"live/live.json")
        require(live["deniedControl"] and live["standalone"] and live["reattached"] and
                live["build"]==route["build"] and live["firstPresented"]==live["consumedFrame"],
                "Live and standalone checks are incomplete")
        require(math.isfinite(live["interpolation"]) and 0<=live["interpolation"]<=1,
                "Invalid live interpolation")
        stills=[]
        for sample in live["samples"]:
            image=sample.get("image")
            if not image:
                continue
            file=image["path"]
            require(Path(file).name==file and sha(out/"live"/file)==image["sha256"],
                    "Changed live capture")
            stills.append(dict(tick=sample["tick"],frame=sample["frame"],image=image))
        require(len(stills)==3 and stills[0]["frame"]<live["firstPresented"]<=stills[1]["frame"]
                and stills[2]["frame"]>stills[1]["frame"],"Live event is not bracketed")
        results["live"]=dict(firstPresented=live["firstPresented"],ticks=live["sampleTicks"],
                             alpha=live["interpolation"],captures=stills,standalone=True)
    return results
def run():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase",choices=("all","native","web","report"))
    parser.add_argument("job",type=Path,help="Fresh proof folder outside the SDK and registry")
    parser.add_argument("--pin",required=True,help="Reviewed sdk.json SHA-256")
    parser.add_argument("--compare",type=Path,help="A prior route folder for a state comparison")
    args=parser.parse_args()
    out=args.job.resolve()
    sdk=Path(os.environ["ENGINE_HOME"]).resolve()
    require(sys.flags.optimize==0,"Run without Python -O. Fixture checks use assertions")
    require(all(root!=out and root not in out.parents for root in (ROOT,sdk)),
            "Choose an external proof folder")
    phase=args.phase
    if phase in ("all","native"):
        out.mkdir(parents=True,exist_ok=False)
    identity=verify(sdk,args.pin)
    proof=out/"inventory.json"
    inputs=[HERE/f for f in ("project.json","compose.py","capture.mjs","harbour.psy",
                 "harbour.game.psy","installed.py","live.py","script_examples.py","suite.py")]
    inputs.extend(ROOT/"tools"/name for name in ("coinstall.py","assemble.py","deliver.mjs",
                  "guestbuild.py","cookcheck.mjs","cookguest/verify.py"))
    inputs.append(ROOT/"tests/weather/verify.py")
    stamp=dict(sdk=identity,fixture={p.relative_to(ROOT).as_posix():sha(p) for p in inputs})
    if phase in ("all","native"):
        gb.write(proof,stamp)
    else:
        require(read(proof)==stamp,"SDK or test definition changed. Use a fresh job")

    def command(*args):
        print("Running",*(str(x) for x in args),flush=True)
        subprocess.run(list(args),cwd=ROOT,check=True)

    def py(file,*args):
        command(sys.executable,"-B",file,*args)

    try:
        if phase in ("all","native"):
            py("tools/coinstall.py",out/"coinstall.json","--project",HERE/"project.json","--tests","--types")
            py(HERE/"compose.py",out/"route")
            py(HERE/"live.py",out/"pier","--prepare")
            py(HERE/"installed.py",out/"catalog")
            py(HERE/"script_examples.py",out/"catalog/catalog.json",out/"scripts")
            py("tests/weather/verify.py",out/"weather")
        if phase in ("all","web"):
            evidence(out,identity,browser=False)
            require(not any((out/n).exists() for n in ("route/standard","route/compact","live")),
                    "Web outputs already exist. Use a fresh job")
            command("node",HERE/"capture.mjs",out/"route")
            py(HERE/"live.py",out/"pier","--resume",out/"live")
        result=evidence(out,identity,browser=phase!="native",previous=args.compare)
    finally:
        require(identity==verify(sdk,args.pin),"SDK changed during qualification")

    file=out/("native.json" if phase=="native" else "summary.json")
    gb.write(file,result)
    print(len(result["locks"]),"packages,",result["methods"],"tools,",
          result["checkpoints"],"commits,",result["weather"],"weather combinations")
    print(file)

if __name__=="__main__":
    run()
