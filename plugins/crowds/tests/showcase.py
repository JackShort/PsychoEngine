"""Install and exercise an editable public Crowds project."""
from common import *
import argparse,os,time,subprocess
SDK=Path(os.environ["ENGINE_HOME"])
sys.path.insert(0,str(SDK/"scripts"))
from author import with_libraries,engine_record

def scene(name):
    return json.loads((ROOT/"profiles"/(name+".json")).read_text())

def author(p,recipe,export=True):
    rev=install(p)
    ex=ROOT/"examples/crowd.psy"
    src=with_libraries(ex)
    params=dict(recipe=recipe,gameplay=with_libraries(ex.with_suffix('.game.psy')),modules={})
    preview=p.call("script.run",source=src,input=dict(**params,preview=True),requestKey="preview")["result"]
    assert preview["accepted"],preview["issues"][:2]
    edit=p.call('script.run',source=src,input=params,requestKey="author")['result']
    revision=edit["revision"]
    ui=ex.with_suffix(".ui")
    interface=json.loads((ui/"config.json").read_text())
    interface.update(jsx=with_libraries(ui/"game.jsx"),css=with_libraries(ui/"game.css"))
    revision=p.call("ui.set",base=revision,requestKey="watch",source=interface)["revision"]
    if not export:return revision
    p.call("workspace.sync",base=revision,requestKey="sync")
    dist=p.export(revision)
    report=dict(revision=revision,build=p.build,project=str(p.root),export=str(dist),session=p.session,
        runtime=engine_record(p.binary,dist,src,params,interface),scenario=recipe,preview=preview,
        lock=p.call("plugin.package.list")["lock"]["crowds"])
    gb.write(p.temp/"author.json",report)
    print("Exported",p.build,recipe["scene"],preview["budget"],flush=True)
    return revision

def record(p,rev,ticks,seed=73):
    run=p.call("run.start",revision=rev,seat=0,seed=seed,requestKey="initial")["run"]
    t0=time.perf_counter()
    r=p.call("run.step",run=run,expectedTick=0,ticks=ticks,requestKey="step")
    assert r["tick"]==ticks,str(r)[:750]
    state=p.call("play.inspect",run=run)["state"]
    rec=p.call("run.recording",run=run)["recording"]
    print("Run",ticks,"time",round(time.perf_counter()-t0,1),str(state)[:690],flush=True)
    gb.write(p.temp/"recording.json",rec)
    gb.write(p.temp/"final.json",state)
    if hasattr(p,"dist"):
        rollup=p.call("run.profile",run=run,center=max(ticks-120,ticks//2),radius=min(120,ticks//2),limit=256)
        assert rollup["digest"]==rec["digest"]
        gb.write(p.temp/"native.json",rollup)
    assert state["confirmed"]==state["issued"] and not state["rejected"],state
    return state


def parity(p):
    rec=p.temp/"recording.json"
    root=next(p.dist.rglob("world.json")).parent
    env=dict(p.env,TRACE=str(SDK/"target/debug/examples/trace"),CLIENT=str(root))
    baseline=json.loads(rec.read_text())
    native=subprocess.run(["node",SDK/"tests/plugins/trace.mjs",root,rec],
        text=True,env=env,capture_output=True,timeout=480)
    assert native.returncode==0,native.stderr[-2000:]
    assert baseline["digest"] in native.stdout,native.stdout
    gb.write(p.temp/"parity.json",dict(states=baseline["ticks"]+1,digest=baseline["digest"],
        trace=native.stdout.strip()))
    print(native.stdout.strip(),flush=True)
    if (p.temp/"author.json").is_file() and json.loads((p.temp/"author.json").read_text())["scenario"]["scene"]!="district":
        subprocess.run(["node",ROOT/"tests/observe.mjs",p.temp],env=env,
            timeout=360,check=True)


if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("directory",type=Path)
    cli.add_argument("recipe",nargs="?",default="procession")
    cli.add_argument("--ticks",type=int)
    cli.add_argument("--trace",action="store_true",help="Compare every native ledger with sealed Wasm and save the diagnostic stream")
    cli.add_argument("--network",action="store_true",help="Run delayed-input and late-observer trial for arena")
    args=cli.parse_args()
    target=args.directory.resolve();target.mkdir(parents=True)
    p=gb.Project(target)
    recipe=scene(args.recipe);rev=author(p,recipe)
    record(p,rev,args.ticks or recipe["ticks"],recipe["seed"])
    if args.trace:parity(p)
    if args.network:
        if recipe["scene"]!="arena":raise ValueError("The late-seat trial requires the arena recipe")
        replay=p.call("script.run",requestKey="network",source=(ROOT/"tests/late.psy").read_text(),
            input=dict(build=p.build,join=550))["result"]
        gb.write(target/"network.json",replay)
        print("Network converged",replay["corrections"],replay["tick"])
