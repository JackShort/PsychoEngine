"""Black-box G12 public authoring, rollback and replay acceptance."""
from pathlib import Path
import argparse, hashlib, json, os, subprocess, sys, uuid, tempfile, shutil
sys.path[:0]=[str(Path(__file__).resolve().parents[2]/folder) for folder in ("scripts","tests/plugins")]
from author import root, Client, program_file
from engine_fixture import link_folder

def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()

def residents(engine):
    """The processes of this engine that stay between calls on runs."""
    if os.name=="nt":
        # They run from a copy in the user's folder, which `stays_open` sets.
        found=subprocess.run(["powershell","-NoProfile","-Command","Get-Process engine-resident -ErrorAction Ignore | ForEach-Object { \"$($_.Id) $($_.Path)\" }"],
            capture_output=True,text=True,check=False).stdout.splitlines()
        return [int(row.split()[0]) for row in found if Path(row.split(" ",1)[1]).is_relative_to(engine.parent)]
    rows=subprocess.run(["ps","-axo","pid=,command="],capture_output=True,text=True,check=True).stdout.splitlines()
    return [int(row.split()[0]) for row in rows if f"{engine} __resident " in row]

def stays_open(c, engine, revision):
    """Calls on a run give the same with a process that stays, without one, and with one that is killed."""
    env,c.env=c.env,dict(c.env,LOCALAPPDATA=str(engine.parent/"local"))
    def play(mode):
        c.env["ENGINE_RESIDENT"]="0" if mode=="none" else "1"
        rows,calls=[],0
        def call(op,**args):
            nonlocal calls
            calls+=1
            if mode=="killed" and calls%4==0:
                for pid in residents(engine):os.kill(pid,9)
            out=c(op,**args)
            rows.append([op,out.get("tick"),out.get("digest"),out.get("horizon"),out.get("events"),out.get("state"),out.get("receipts")])
            return out
        def put(op,**args):
            return call(op,requestKey=str(uuid.uuid4()),**args)
        r=put("run.start",revision=revision,seat=0)["run"]
        for tick,inp in ((1,dict(record=1,moveX=1)),(61,{})):
            put("run.input",run=r,expectedTick=0,command=dict(id="move"+str(tick),tick=tick,action="input",input=inp))
        for tick in range(0,80,8):
            put("run.step",run=r,expectedTick=tick,ticks=8)
        call("play.inspect",run=r)
        put("run.seek",run=r,expectedTick=80,tick=50)
        put("run.step",run=r,expectedTick=50,ticks=20)
        fork=put("run.fork",run=r,expectedTick=70,tick=40)["run"]
        put("run.input",run=fork,expectedTick=40,command=dict(id="escape",action="input",input=dict(moveX=-1)))
        put("run.step",run=fork,expectedTick=40,ticks=20)
        put("run.step",run=r,expectedTick=70,ticks=5)
        return r,rows
    try:
        # On a busy computer an earlier call may have been slow enough to leave one.
        for pid in residents(engine):os.kill(pid,9)
        want=play("none")[1]
        assert not residents(engine)
        r,rows=play("stays")
        assert rows==want and len(residents(engine))==1,residents(engine)
        # Two callers at once: one call with one key counts once, two calls conflict.
        def both(keys):
            jobs=[subprocess.Popen([c.binary,"run.step",json.dumps(dict(session=c.session,run=r,expectedTick=tick,ticks=3,requestKey=k))],
                env=c.env,cwd=root,stdout=subprocess.PIPE,text=True) for k in keys]
            return [json.loads(job.communicate(timeout=60)[0]) for job in jobs]
        tick,key=75,str(uuid.uuid4())
        one,two=both([key,key])
        # The loser of the race may get the receipt or a conflict, which names the tick too.
        done=[v for v in (one,two) if "code" not in v]
        assert done and all(v["tick"]==tick+3 for v in done) and (len(done)==1 or one==two),(one,two)
        tick+=3
        out=both([str(uuid.uuid4()),str(uuid.uuid4())])
        assert sorted(v.get("code","") for v in out)[0]=="" and sum(v.get("code","").endswith("_conflict") for v in out)==1,out
        assert c("run.inspect",run=r)["tick"]==tick+3
        # Another session of the same project does not get this run.
        mine=c.session
        project=c("session.attach")["project"]
        c.session=None
        c.session=c("session.open",project=project,requestKey=str(uuid.uuid4()))["session"]
        try:
            c("run.inspect",run=r)
            raise AssertionError("a run of another session was given out")
        except RuntimeError as e:
            assert "different session" in str(e),str(e)
        c.session=mine
        assert play("killed")[1]==want
    finally:
        for pid in residents(engine):os.kill(pid,9)
        c.env=env
    print("Worlds that stay open changed nothing",flush=True)

def run(folder, engine, reuse=False, browser=True):
    home=Path(os.environ["ENGINE_HOME"])
    host=[engine,*sorted((home/"target/client").iterdir()),*sorted((home/"web").iterdir())]
    host=[p for p in host if p.is_file()]
    before={p.name:sha(p) for p in host}
    if not reuse:
        subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/echo.venom","--out",folder,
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
    src=(root/"tests/fixtures/echo.game.venom").read_text()
    rewind=(root/"tests/fixtures/echo.modules/rewind.venom").read_text()
    play=json.loads((Path(report["project"])/"game.json").read_text())["play"]
    version2=src.replace("s.links >= 7u64","s.links >= 16u64")
    assert version2!=src
    rev=patch([script("game",version2),script("rewind",rewind),game(play)])
    upgrade=put("run.reload",run=r,revision=rev,expectedTick=88)
    assert upgrade["digest"]==mid["digest"] and upgrade["patches"],upgrade
    bad_migrate=(
        '@deterministic\n'
        'pub fn migrate(_state: str, _from: u32) -> Result<str, str> {\n'
        '    .Ok("{\\"path\\":17}")\n'
        '}\n\n'
        '@deterministic\npub fn step('
    )
    broken_src=version2.replace("@deterministic\npub fn step(",bad_migrate)
    assert broken_src!=version2
    broken=patch([script("game",broken_src)])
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
    fault_tick=(
        '    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n'
        '    if tick == 85u64 {\n'
        '        let total = 0u64\n'
        '        for i in 0u64..50000u64 {\n'
        '            total += i\n'
        '        }\n'
        '        let _ = total\n'
        '    }\n'
        '    let schedule_dissolve = false'
    )
    fault=rewind.replace("    let schedule_dissolve = false",fault_tick)
    assert fault!=rewind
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
    stays_open(c,engine,clean)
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
