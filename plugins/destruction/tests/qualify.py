"""Run a reproducible qualification on an external, pinned SDK. No publishing."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess
import sys
import time

HERE=Path(__file__).resolve().parent
PLUGIN=HERE.parent
REGISTRY=PLUGIN.parents[1]
SDK=Path(os.environ["ENGINE_HOME"]).resolve()
PY=[sys.executable,"-B"]


def commands(phase,out,pin):
    """Return task, full argv. Neither tests nor launches modify the SDK."""
    if phase=="unit":
        yield "release",[*PY,REGISTRY/"tools/guestproof.py",PLUGIN,
              "--permissions",REGISTRY/"permissions.json","--pin",pin,"--output",out/"package.json"]
        for name in ("partition","rank"):
            binary=out/(name+"-oracle")
            yield "build-"+name,["rustc","--edition","2024","-O","--test",HERE/(name+".rs"),"-o",binary]
            yield name,[binary]
        yield "convex-patterns",[*PY,PLUGIN/"cook/solid-stress.py",out/"patterns"]
        yield "library-volumes",[*PY,HERE/"volumes.py",out/"library-volumes"]
        yield "fitted",[*PY,PLUGIN/"cook/fitted-proof.py",out/"fitted"]
        yield "publication",[*PY,PLUGIN/"cook/publication-size.py",out/"publication"]
        yield "background",[*PY,PLUGIN/"cook/publication-size.py",out/"background","--background"]
        yield "boundaries",[*PY,PLUGIN/"cook/stress.py",out/"boundaries.json"]
        yield "preparation",[*PY,HERE/"preparation.py",out/"fractures.json","--seeds","24"]
        yield "surfaces",[*PY,HERE/"surfaces.py","--out",out/"surfaces.json","--seeds","32"]
        for k in ("library_transactions","imported","materials","interaction","pressure","residency",
                  "loads","replica","observe","owner_motion","projections"):
            yield k,[*PY,HERE/(k+".py"),"--out",out/(k+".json")]
        yield "switch",[*PY,HERE/"switch.py"]
    elif phase=="exports":
        yield "solid",[*PY,PLUGIN/"cook/solid-proof.py",out/"solid"]
        yield "installed",[*PY,PLUGIN/"cook/installed.py",out/"installed"]
        yield "visuals",[*PY,HERE/"visuals.py",out/"visuals"]
        yield "safety",[*PY,HERE/"safety.py","--out",out/"repair.json","--web",out/"safety"]
        for k in ("journal","bridge","village","asteroid","portal","vehicle","breach","spill","coupons","contacts","cascade","policy","illumination","cargo","pontoons",
                  "cosmetic","effects","cells","cleanup","forest","canvas","entry","traffic",
                  "delivery","static","canvas-bar"):
            name={"spill":"breach","static":"delivery","canvas-bar":"canvas"}.get(k,k)
            extra={"bridge":["--authored"],"village":["--authored"],"asteroid":["--oblique","--convex","--scoped"],"vehicle":["--scoped"],
                   "spill":["--spill"],"static":["--without"],"canvas-bar":["--bar"]}.get(k,[])
            yield k,[*PY,HERE/(name+".py"),"--out",out/k,*extra]
    elif phase=="web":
        yield "solid",["node",PLUGIN/"cook/check.mjs",out/"solid"]
        yield "installed",["node",PLUGIN/"cook/check.mjs",out/"installed"]
        yield "visuals",["node",PLUGIN/"author/preview.mjs",out/"visuals"]
        yield "compact-visuals",["node",PLUGIN/"author/preview.mjs",out/"visuals","--compact"]
        for k in ("safety","journal","bridge","village","asteroid","portal","vehicle","breach","spill","coupons",
                  "contacts/separate","contacts/span","cascade","policy","illumination","cargo","pontoons","cosmetic","effects","cells",
                  "cleanup","forest","canvas","canvas-bar","entry","traffic","delivery","static"):
            test="cargo" if k=="pontoons" else k if k in ("cosmetic","effects","cleanup","entry","policy","illumination","cargo") else "capture"
            yield k.replace("/","-"),["node",HERE/(test+".mjs"),out/k]
        for k in ("delivery","static"):
            yield k+"-player",["node",HERE/"player.mjs",out/k]
    elif phase=="cinema":
        for k in ("bridge","village","asteroid"):
            yield k,[*PY,HERE/"cinema.py",out/"cinema","--scene",k,"--webm"]
    elif phase=="measure":
        for k in ("delivery","static"):
            yield k,[*PY,HERE/"timing.py",out/k,out/(k+"-cost"),"--extended"]


def inventory(pin):
    assert Path(os.environ["ENGINE"]).resolve()==(SDK/"engine").resolve()
    subprocess.run([*PY,SDK/"scripts/plugin-sdk.py",SDK,"--verify","--expect",pin],
                   check=True,stdout=subprocess.DEVNULL)
    files={name:hashlib.sha256((PLUGIN/name).read_bytes()).hexdigest()
           for name in json.loads((PLUGIN/"plugin.json").read_text())["files"]}
    return {"sdk":pin,"files":files,"packages":{
        f.parent.name:hashlib.sha256(f.read_bytes()).hexdigest()
        for f in sorted((REGISTRY/"plugins").glob("*/plugin.json"))
        if f.parent.name in ("destruction","atmosphere","character-animation","crowds","vehicles",
                             "vegetation","fluids","cloth","ocean")}}


def save(file,data):
    swap=file.with_suffix(".part")
    swap.write_text(json.dumps(data,indent=2,sort_keys=True)+"\n")
    swap.replace(file)


def main():
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument("phase",choices=["unit","exports","web","cinema","measure"])
    a.add_argument("job",type=Path)
    a.add_argument("--pin",required=True,help="Independently reviewed SDK SHA-256")
    a.add_argument("--only",nargs="+",help="Run individual tasks in the selected phase")
    args=a.parse_args()
    out=args.job.resolve()
    if out==REGISTRY or REGISTRY in out.parents or SDK in out.parents or out==SDK:
        a.error("Use a fresh directory outside the registry and SDK")
    out.mkdir(parents=True,exist_ok=True)
    jobs=dict(commands(args.phase,out,args.pin))
    selected=args.only or list(jobs)
    if set(selected)-set(jobs):a.error("Tasks are "+", ".join(jobs))
    root=out/("results-"+args.phase)
    root.mkdir(exist_ok=True)
    before=inventory(args.pin)
    lock=out/(args.phase+".json")
    record=json.loads(lock.read_text()) if lock.exists() else dict(before=before,tasks={})
    for other in ("unit","exports","web","cinema","measure"):
        saved=out/(other+".json")
        if saved.exists() and json.loads(saved.read_text())["before"]!=before:
            a.error("SDK, guest files or package manifests changed. Use a fresh job")
    record["planned"]=list(jobs)
    failed=[]
    for name in selected:
        cmd=[str(x) for x in jobs[name]]
        log=root/(name+".log")
        if log.exists():
            a.error("Preserve previous evidence in "+str(log)+" and use a new job")
        print("Running",args.phase,name,flush=True)
        t=time.monotonic()
        with log.open("x") as f:
            code=subprocess.run(cmd,cwd=PLUGIN,stdout=f,stderr=subprocess.STDOUT).returncode
        report=dict(argv=cmd,seconds=time.monotonic()-t,exit=code,log=str(log.relative_to(out)))
        if code:
            failed.append(name)
            print(name,code,log.read_text(errors="replace")[-800:],flush=True)
        else:
            print(name,"completed in",round(report["seconds"],2),"s",flush=True)
        record["tasks"][name]=report
        save(lock,record)
    record["missing"]=sorted(set(jobs)-record["tasks"].keys())
    record["after"]=inventory(args.pin)
    record["complete"]=not record["missing"] and all(x["exit"]==0 for x in record["tasks"].values()) and before==record["after"]
    save(lock,record)
    assert before==record["after"]
    if failed:raise SystemExit("Failed tasks "+", ".join(failed))
    if args.phase=="measure":
        print("The task status covers collection. Check the performance verdicts in each summary.json.")


if __name__=="__main__":
    main()
