"""Black-box desktop CLI proof. Python only orchestrates the test.

Run prepare against a staged immutable engine and a populated browser cache.
Then run browser in a GPU slot using the same arguments and output directory.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess


def save(path,value):
    path.write_text(json.dumps(value,indent=2)+"\n")


def sha(path):
    with path.open("rb") as f:
        h=hashlib.sha256()
        for chunk in iter(lambda:f.read(262144),b""):h.update(chunk)
    return h.hexdigest()


def run(args):
    out=args.out.resolve()
    out.mkdir(parents=True,exist_ok=True)
    home=out/"clean home"
    home.mkdir(exist_ok=True)
    exe=args.engine.resolve()
    browser=args.cache.resolve()
    env={k:os.environ[k] for k in ("SYSTEMROOT","WINDIR","TEMP","TMP","TMPDIR","XDG_RUNTIME_DIR")
         if k in os.environ}
    env.update(HOME=str(home),USERPROFILE=str(home),PATH=str(out/"no-tools"),HEADLESS="1",
               ENGINE_STATE=str(out/"service"),PSYCHOENGINE_BROWSER_OFFLINE="1",
               PSYCHOENGINE_BROWSER_CACHE=str(browser))
    def invoke(argv,fail=False,**override):
        result=subprocess.run([str(exe),*argv],env=dict(env,**override),cwd=out,text=True,
                              capture_output=True,timeout=420)
        if bool(result.returncode)!=fail:
            raise RuntimeError(f"{argv[0]} exited {result.returncode} {result.stdout[:1800]} {result.stderr[:480]}")
        return json.loads(result.stdout)
    session=None
    def call(op,**params):
        if session:params["session"]=session
        return invoke([op,json.dumps(params,separators=(",",":"))])
    def write(op,key,**params):
        return call(op,requestKey=key,**params)
    status=invoke(["browser","status"])
    assert status["ready"] and status["offline"] and len(status["components"])==3
    assert all(v["source"]=="managed" for v in status["components"].values())
    pins=dict(engine=sha(exe),browser=status)
    if args.phase=="prepare":
        empty=dict(PSYCHOENGINE_BROWSER_CACHE=str(out/"empty cache"))
        previous=set((out/"empty cache").rglob("*"))
        missing=invoke(["browser","status"],**empty)
        assert not missing["ready"] and missing["downloadBytes"]>0
        assert set((out/"empty cache").rglob("*"))==previous
        refusal=invoke(["browser","install"],fail=True,**empty)
        assert "offline" in str(refusal).lower(),refusal
        check=invoke(["browser","verify"])
        assert check["verified"]
        save(out/"checks.json",dict(initial=missing,refusal=refusal,verify=check))
        project=out/"capsule"
        write("project.create","project",template="blank",id="capsule",path=str(project))
        opened=write("session.open","session",project=str(project),branch="main")
        session=opened["session"]
        ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
             dict(op="set",entity="camera",component="Transform",field="translation",value=[0,1.8,5]),
             dict(op="set",entity="camera",component="Camera",field="target",value=[0,1,0]),
             dict(op="create",id="seed",at=[0,1,0],components=dict(Visual=dict(
               kind="capsule",size=[1.18,2,1.18],segments=32,color="#eb6825",roughness=.34))),
             dict(op="create",id="pedestal",at=[0,-.08,0],components=dict(Visual=dict(
               kind="cylinder",size=[3,.16,3],segments=32,color="#243b50",bevel=.04)))]
        revision=write("scene.patch","compose",ops=ops,base=opened["revision"])["revision"]
        write("workspace.sync","sync",base=revision)
        job=write("build.create","seal",revision=revision)
        while job["state"] in ("queued","running","interrupted"):
            job=call("job.wait",job=job["id"],timeoutMs=120000)
        assert job["state"]=="succeeded",job
        bid=job["build"]
        call("build.verify",build=bid)
        write("export.web","export-local",build=bid,path="dist/capsule")
        manifest=json.loads((project/"dist/capsule/manifest.json").read_text())
        private={"preview.mjs","host.mjs","harness.mjs","cinema-worker.mjs","measure.mjs","playwright"}
        assert private.isdisjoint(manifest["files"])
        for file in (project/"dist").rglob("*.mjs"):
            assert "listenLocal" not in file.read_text()
        save(out/"proof.json",dict(pins=pins,build=bid,session=session,revision=revision,
                                    module=manifest["files"]["player_bg.wasm"]["sha256"]))
        print("Offline verification and sealed export",bid)
        return
    sealed=json.loads((out/"proof.json").read_text())
    assert sealed["pins"]==pins,"Keep the browser and executable pinned"
    session=sealed["session"]
    build=sealed["build"]
    try:
        first,again=[write("render.capture",k,build=build,resolution=[640,360],warmup=2,tick=12,
                           jitter=False) for k in ("first","again")]
        assert not first["warm"] and again["warm"]
        assert first["digest"]==again["digest"]
        assert first["image"]["digest"]==again["image"]["digest"]
        image=Path(first["previews"][0]).read_bytes()
        assert image==Path(again["previews"][0]).read_bytes()
        (out/"capsule.png").write_bytes(image)
        save(out/"preview.json",dict(first=first,again=again))
    finally:
        call("render.close")
    opened=write("runtime.open","live",build=build,width=640,height=360)
    instance=opened["instance"]
    try:
        attached=write("runtime.attach","observer",instance=instance)["attachment"]
        state=call("runtime.list")
        assert any(row["instance"]==instance and row["state"]=="running" for row in state["instances"])
        live=call("runtime.query",attachment=attached,parts=["passes","renderer"])
        assert live["stamp"]["gpuFrame"]>0
        save(out/"live.json",dict(opened=opened,state=state,frame=live["stamp"]))
    finally:
        write("runtime.close","close",instance=instance)
    assert not any(r["instance"]==instance for r in call("runtime.list")["instances"])
    print("Preview cold/warm and live host",live["stamp"])


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("phase",choices=["prepare","browser"])
    p.add_argument("engine",type=Path)
    p.add_argument("cache",type=Path)
    p.add_argument("out",type=Path)
    run(p.parse_args())
