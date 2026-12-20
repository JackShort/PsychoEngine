"""Run a resumable VFX comparison on a single sealed SDK and package.

Start from the engine root with a fresh result directory. Browser phases
require the same local WebGPU and Node configuration as the engine tests.
Nothing is uploaded or acquired.
"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT=Path(__file__).resolve().parents[3]
PLUGIN=ROOT/"plugins/vfx"
HERE=PLUGIN/"tests"


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk",type=Path)
    parser.add_argument("package",type=Path)
    parser.add_argument("root",type=Path)
    parser.add_argument("--expect",required=True,help="Reviewed SHA-256 of sdk.json")
    parser.add_argument("--phase",choices=["all","native","browser","report"],default="all")
    parser.add_argument("--only",nargs="+",help="Only run the named checks, repeating completed checks")
    parser.add_argument("--witchlight",action="store_true",help="Also compare a local, licensed copy of Witchlight")
    args=parser.parse_args()
    sdk,package,out=(p.resolve() for p in (args.sdk,args.package,args.root))
    out.mkdir(parents=True,exist_ok=True)
    native,web=args.phase in ("native","all"),args.phase in ("browser","all")
    source=json.loads((package/"plugin.json").read_bytes())
    assert source["id"]=="vfx"
    reviewed=json.loads((HERE/"permissions.json").read_bytes())
    assert sorted(source["permissions"])==sorted(reviewed)
    assert digest(sdk/"sdk.json")==args.expect
    subprocess.run([sys.executable,"-B",ROOT/"scripts/plugin-sdk.py",sdk,"--verify","--expect",args.expect],
        cwd=ROOT,check=True,stdout=subprocess.DEVNULL)
    files=["plugin.json",*source["files"]]
    pins=dict(sdk=args.expect,version=source["version"],files={k:digest(package/k) for k in sorted(files)})
    marker=out/"qualification-input.json"
    if marker.exists():
        assert json.loads(marker.read_bytes())==pins,"Use a fresh directory when the SDK or package changes"
    else:
        marker.write_text(json.dumps(pins,indent=2)+"\n")
    from pinned import cli as native_cli
    entry=native_cli(sdk)
    env={**os.environ,"VFX_SDK":str(sdk),"VFX_SDK_SHA256":args.expect,
         "VFX_PACKAGE":str(package),"VFX_STUDIO":str(out/"controller"),
         "VFX_SIM_OUT":str(out/"vfx-sim"),"ENGINE_HOME":str(sdk),
         "ENGINE_STATE":str(out/"sandbox"),"PYTHONDONTWRITEBYTECODE":"1"}
    env.pop("ENGINE_SOCKET",None)
    progress=out/"steps.json"
    book=json.loads(progress.read_bytes()) if progress.exists() else {}
    failures=[]
    seen=set()

    def run(name,command,**extra):
        seen.add(name)
        if args.only and name not in args.only:return
        log=out/(name+".log")
        if not args.only and log.exists() and book.get(name,{}).get("exit")==0 and book[name]["log"]==digest(log):
            print("Reusing",name,flush=True)
            return
        print("Checking",name,flush=True)
        start=time.monotonic()
        with log.open("wb") as stream:
            process=subprocess.run(list(map(str,command)),env={**env,**extra},cwd=ROOT,
                                   stdout=stream,stderr=subprocess.STDOUT)
        book[name]=dict(exit=process.returncode,log=digest(log),seconds=round(time.monotonic()-start,3))
        temp=out/"steps.tmp"
        temp.write_text(json.dumps(book,indent=2)+"\n")
        temp.replace(progress)
        if process.returncode:
            failures.append(name)
            print(name,"failed",log.read_text(errors="replace")[-700:],flush=True)
        else:
            print("Passed",name,flush=True)

    def data(key):return out/("vfx-"+key)
    def tool(name,program,key,*extra):
        return run(name,[sys.executable,"-B",HERE/(program+".py"),package,data(key),*extra])
    choices="presets/prism-fan.json" in source["files"]
    events="presets/cooling-sparks.json" in source["files"]
    migration=source["wasm"]["manifest"]["simulation"].get("onInputChange")
    ranked="startPriority" in source["wasm"]["manifest"]["simulation"].get("methods",{})
    if native:
        if choices:
            tool("choices","choices","choices",entry)
        if ranked:
            tool("explain","explain","explain",entry)
            tool("priority","priority","priority",entry,"--explain")
        for key in ["discovery","repair","adaptive","knots","motion","contacts","portable","resources"]:
            tool(key,key,key)
        tool("lamps","native_lights","lamps",entry,"--full-burst")
        if events:
            tool("module-events","module_events","module-events",entry,"--pressure")
            run("events-control",[sys.executable,"-B",HERE/"event_views.py","prepare",package,data("module-events")])
        if migration:
            tool("epochs","input_epochs","epochs",entry)
            run("prepare-live-input",[sys.executable,"-B",HERE/"live_input.py","prepare",package,data("live-input"),entry])
            tool("prepare-products","input_graphics","products","prepare","--engine",entry)
        tool("waterfall","falls","f",384)
        tool("reduced","falls","small",64)
        tool("portal","portal","portal")
        tool("direct","portal","portal-direct","--direct")
        if args.witchlight:
            tool("gameplay","parity","parity")
        run("simulation",[sys.executable,"-B",PLUGIN/"sim/tests/probe.py","--engine",entry,
                          "--client",sdk/"target/client"])
        deps=ROOT/"target/debug/deps"
        def latest(name):
            return max(deps.glob("lib"+name+"-*.rlib"),key=lambda f:f.stat().st_mtime)
        run("compile-module",["rustc","--test","--edition","2024",PLUGIN/"modules/tests.rs",
            "-L","dependency="+str(deps),"--extern","naga="+str(latest("naga")),
            "--extern","serde_json="+str(latest("serde_json")),"-o",out/"module-test"])
        run("module-reference",[out/"module-test"],VFX_MODULE_RECORD=str(out/"cool.json"))
        run("shader",[sys.executable,"-B",PLUGIN/"modules/qualify.py",sdk,out/"cool.json",out/"cooling"])
    if web:
        if migration:
            run("live-input",[sys.executable,"-B",HERE/"live_input.py","live",package,data("live-input"),entry])
            for profile in ("standard","compact"):
                tool("products-"+profile,"input_graphics","products",profile,"--engine",entry,"--profile-lock")
        run("lighting",["node",HERE/"lighting.mjs",data("f"),out/"lighting"])
        for profile,capacity in [("standard",384),("compact",64)]:
            if choices:
                run("choices-"+profile,["node",HERE/"choices.mjs",data("choices"),profile])
            run("lamps-"+profile,["node",HERE/"native_lights.mjs",data("lamps"),profile])
            if events:
                run("events-"+profile,["node",HERE/"event_views.mjs",data("module-events"),profile])
                run("event-rows-"+profile,[sys.executable,"-B",HERE/"event_views.py",profile,package,data("module-events")])
            for scene in ["f","small","adaptive","motion","knots","contacts","portal"]:
                program="sheet" if scene in ["f","small"] else scene
                run(scene+"-"+profile,["node",HERE/(program+".mjs"),data(scene),profile])
            tool("preview-"+profile,"sweep","sweep",profile,capacity)
        tool("documentation","discovery","documentation","gpu")
        tool("authoring","authoring","f","--browser")
        tool("live","live","f")
        tool("art","graphics","graphics","standard","compact","commit")
        tool("resources-views","resources","resources","standard","compact")
        run("art-game",["node",HERE/"graphics.mjs"],W="800",H="480",REPORT=str(data("graphics")/"effect"))
        run("cooling",["node",PLUGIN/"modules/browser.mjs",sdk,out/"cooling"])
        portable=data("portable")
        recipient=portable/"recipient"
        for key,report,script in [("lit","effect",HERE/"standalone.mjs"),
                                  ("base","restored",sdk/"tests/plugins/particles.mjs")]:
            run(key,["node",script],W="1000",H="640",REPORT=str(recipient/report),FRAMES=str(portable/key))
        if (recipient/"effect/author.json").exists():
            export=json.loads((recipient/"effect/author.json").read_bytes())["export"]
            run("loss",["node",sdk/"tests/plugins/shipping.mjs",export,portable/"loss.json",portable/"recovered.png"])
        run("film",[sys.executable,"-B",HERE/"portal-film.py",data("portal"),"--engine",entry])
        run("clocks",["node",HERE/"portal-clock.mjs",data("portal")])
    if args.phase in ("all","report") and not failures:
        run("report",[sys.executable,"-B",HERE/"qualify.py",sdk,package,"",out/"simulation.log",
                      out/"evidence.json","--root",out]+(["--gameplay"] if args.witchlight else []))
    if args.only and set(args.only)-seen:
        parser.error("Unknown or unavailable checks "+str(set(args.only)-seen))
    if failures:
        raise SystemExit("Failed "+", ".join(failures))

if __name__=="__main__":
    main()
