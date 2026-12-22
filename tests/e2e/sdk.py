"""Black-box G12 public authoring, rollback and replay acceptance."""
from pathlib import Path
import argparse, hashlib, json, os, subprocess, sys, uuid, tempfile, shutil
sys.path[:0]=[str(Path(__file__).resolve().parents[2]/folder) for folder in ("scripts","tests/plugins")]
from author import root, Client, program_file
from engine_fixture import link_folder

def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()

def run(folder, engine, reuse=False, browser=True):
    home=Path(os.environ["ENGINE_HOME"])
    host=[engine,*sorted((home/"target/client").iterdir()),*sorted((home/"web").iterdir())]
    host=[p for p in host if p.is_file()]
    before={p.name:sha(p) for p in host}
    if not reuse:
        subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/echo.psy","--out",folder,
                        "--engine",engine,*(["--browser"] if browser else [])],cwd=root,check=True,timeout=300)
    report=json.loads((folder/"author.json").read_text())
    bid=report["build"]
    c=Client(engine,folder/"state")
    c.session=report["session"]
    def put(op,**args):
        return c(op,requestKey=str(uuid.uuid4()),**args)
    def start(**kw):
        return put("run.start",**kw)["run"]
    def state(r):
        return c("play.inspect",run=r)
    def step(r,t,n):
        return put("run.step",run=r,expectedTick=t,ticks=n)
    def recording(r):
        return c("run.recording",run=r)["recording"]
    def events(r):
        rows=c("run.events",run=r,limit=256)["rows"]
        assert len(rows)<256
        for e in rows:e.pop("sequence",None)
        return rows
    def paths(r):
        for tick,inp in ((1,dict(record=1,moveX=1)),(61,{})):
            put("run.input",run=r,expectedTick=0,command=dict(id="move"+str(tick),tick=tick,action="input",input=inp))
    def patch(ops):
        base=c("session.attach")["revision"]
        return put("scene.patch",base=base,ops=ops)["revision"]
    def script(id,src):
        return dict(op="script.set",id=id,source=src)
    def game(config):
        return dict(op="game.set",field="play",value=config)
    r=start(build=bid,seat=0)
    paths(r)
    live=step(r,0,88)
    assert live["tick"]==88 and live["error"] is None,live
    mid=recording(r)
    bindings=c("play.bindings",run=r)
    profile=c("run.profile",run=r)
    print("Moving echo",mid["digest"],"profiling",list(profile.keys()),flush=True)
    assert "rewind" in json.dumps(bindings) and profile["digest"]==mid["digest"]
    assert any(row["module"]=="rewind" and row["invocations"]>0 for row in profile["rows"]),profile["rows"]
    snap=put("run.snapshot",run=r,name="moving",expectedTick=88)
    fork=put("run.fork",run=r,tick=88,expectedTick=88)["run"]
    put("run.input",run=fork,expectedTick=88,command=dict(id="escape",action="input",input=dict(moveX=-1)))
    alt=step(fork,88,72)
    assert not state(fork)["state"]["open"] and alt["tick"]==160
    final=step(r,88,72)
    rec=recording(r)
    log=events(r)
    print("Final",rec["ticks"],[e["kind"] for e in log][:32],flush=True)
    assert state(r)["state"]["open"] and final["tick"]<160
    messages=[json.loads(e["detail"]) for e in log if e["kind"]=="message.sent"]
    assert any(e["name"]=="retrace" and e["to"].endswith("/walk") and e["from"]=="world" for e in messages)
    assert {"timer.cancelled","audio","entity.spawn"}.issubset({e["kind"] for e in log})
    b=start(build=bid,recording=mid)
    assert recording(b)==mid
    assert step(b,88,72)["digest"]==final["digest"] and events(b)==log
    active=put("run.restore",run=r,expectedTick=final["tick"],snapshot=snap["snapshot"])
    assert active["digest"]==mid["digest"]
    put("run.seek",run=r,expectedTick=88,tick=34)
    assert step(r,34,54)["digest"]==mid["digest"]
    check=dict(recording=rec,moving=mid,events=log,bindings=bindings,profile=profile)
    (folder/"evidence.json").write_text(json.dumps(check,indent=2))
    print("Recovered, replayed and branched",flush=True)
    # Make one rule stricter, with a compatible reload while the echo exists.
    src=(root/"tests/fixtures/echo.game.psy").read_text()
    rewind=(root/"tests/fixtures/echo.modules/rewind.psy").read_text()
    play=json.loads((Path(report["project"])/"game.json").read_text())["play"]
    version2=src.replace("s.links>=7","s.links>=16")
    assert version2!=src
    rev=patch([script("game",version2),script("rewind",rewind),game(play)])
    upgrade=put("run.reload",run=r,revision=rev,expectedTick=88)
    assert upgrade["digest"]==mid["digest"] and upgrade["patches"],upgrade
    broken=patch([script("game",version2.replace("return {step,","return {migrate(s){s.path=17;return s},step,"))])
    previous=recording(r)
    try:
        put("run.reload",run=r,revision=broken,expectedTick=88)
        raise AssertionError("invalid migration accepted")
    except RuntimeError as e:
        assert "migration_rejected" in str(e) and "path" in str(e),str(e)
        rejected=str(e)
    assert previous==recording(r)
    late=step(r,88,100)
    assert late["tick"]==rec["ticks"]+9 and state(r)["state"]["open"],late
    changed=recording(r)
    restored=start(revision=rev,baseBuild=bid,recording=changed)
    assert recording(restored)==changed
    print("Reloaded, refused invalid migration, reproduced",late["tick"],flush=True)
    # Trigger a bounded behavior failure while other late tick work is pending.
    play["sdk"]["behaviors"]["rewind"]["budget"]=3000
    fault=rewind.replace("function onTick(c){","function onTick(c){if(c.tick===85){let total=0;for(let i=0;i<50000;i++)total+=i}")
    fail=patch([game(play),script("game",version2),script("rewind",fault)])
    lab=start(revision=fail,seat=0)
    paths(lab)
    ok=step(lab,0,84)
    assert ok["tick"]==84 and not ok["error"],ok
    safe=recording(lab)
    original_events=events(lab)
    failed=step(lab,84,2)
    assert failed["error"] and failed["tick"]==84,failed
    assert failed["digest"]==ok["digest"] and recording(lab)==safe and events(lab)==original_events
    # Check the rule again as an independently exported build.
    clean=patch([game(json.loads((Path(report["project"])/"game.json").read_text())["play"]),
                 script("rewind",rewind)])
    job=put("build.create",revision=clean)
    v2=c("job.wait",job=job["id"])
    assert v2["state"]=="succeeded",v2
    build=v2["build"]
    c("build.verify",build=build)
    put("export.web",path="dist/second-"+build,build=build)
    test=start(build=build,seat=0)
    paths(test)
    assert step(test,0,175)["tick"]==late["tick"] and state(test)["state"]["open"]
    if browser:
        for target in [bid,build]:
            route=put("route.play",route="switches",runner="browser",build=target)
            assert route["verdict"]=="pass"
        env=dict(os.environ,REPORT=str(folder),FRAMES=str(folder/"controls"))
        for script_name in ("sdk-browser","sdk-echo"):
            subprocess.run(["node","tests/e2e/"+script_name+".mjs"],cwd=root,env=env,check=True,timeout=120)
    after={p.name:sha(p) for p in host}
    assert before==after,"Host changed during test"
    proof=dict(sha256=before,revision=report["revision"],build=bid,moving=mid["digest"],first=rec["ticks"],
        second=late["tick"],changedBuild=build,changedRecording=changed,refused=rejected,failed=failed["error"],
        rollbackDigest=safe["digest"],nativeOnly=not browser)
    (folder/"sdk-proof.json").write_text(json.dumps(proof,indent=2))
    print("PASS",bid,build,proof["failed"])
if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--folder",type=Path,required=True)
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--reuse",action="store_true")
    p.add_argument("--native",action="store_true")
    args=p.parse_args()
    folder=args.folder.resolve()
    folder.mkdir(parents=True,exist_ok=True)
    # Keep concurrent work on the engine outside both halves of this
    # comparison. The engine itself still revalidates every scheduled input.
    with tempfile.TemporaryDirectory(prefix="sdk-",dir=folder) as temporary:
        home=Path(temporary)
        for name in ("web","target/client"):
            shutil.copytree(root/name,home/name)
        link_folder(home/"tests",root/"tests")
        source=program_file(args.engine)
        engine=home/("engine"+source.suffix)
        shutil.copy2(source,engine)
        os.environ["ENGINE_HOME"]=str(home)
        run(folder,engine,args.reuse,not args.native)
