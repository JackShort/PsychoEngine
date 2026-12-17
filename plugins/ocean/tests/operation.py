"""Public package, engine, CLI, MCP, scripted and optional WebGPU acceptance."""
import argparse
import json
import math
import os
import shutil
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from build import PERMISSIONS, ROOT, guestbuild as gb
import guestproof as gp

TICK = 180
FIRST = [1.5,.5,-1]
# Cover a non-aligned box with all four texture quadrants and the tile seams.
GRID = [[(i-8)*3.71,.5,(j-8)*2.93] for i in range(16) for j in range(16)]


def scene(p):
    terrain = dict(form="flat",elevation=-12,water="sea",waterColor="#175477",
                   hydrology={"bodies":[dict(id="base",kind="ocean",height=-2,drag=6)]})
    body = dict(kind="dynamic",shape=dict(type="sphere",radius=.3),buoyancy=2,canSleep=False)
    visual = dict(kind="sphere",size=[.6,.6,.6],color="#FCBD37",segments=24)
    ops = [dict(op="terrain.configure",value=terrain),
           dict(op="game.set",field="environment.waterY",value=-2),
           dict(op="script.set",id="game",source=(HERE/"legacy.game.psy").read_text()),
           dict(op="set",entity="camera",component="Transform",field="translation",value=[0,6,7]),
           dict(op="set",entity="camera",component="Camera",field="target",value=[0,0,0]),
           dict(op="create",id="float",at=[3,13.55,0],components=dict(Body=body,Visual=visual))]
    return p.call("scene.patch",base=p.base,ops=ops,requestKey="scene")["revision"]
def measure(p, rev, tag, active):
    def request(op,label,**args):
        return p.call(op,requestKey=tag+"/"+label,**args)
    def step(t,d):
        r=request("run.step",str(t)+"+"+str(d),run=run,expectedTick=t,ticks=d)
        assert r["tick"]==t+d, r.get("failure")
        return r["digest"]
    def surface(pts=(FIRST,)):
        return p.call("water.query",run=run,points=pts)
    def pose():
        actors = p.call("play.actors",run=run)["rows"]
        return next(a["translation"] for a in actors if a["id"]=="float")

    if p.call("session.attach")["revision"]==rev:
        request("workspace.sync","source",base=rev)
        assert (p.root/"scripts/game.psy").read_text().strip()==(HERE/"legacy.game.psy").read_text().strip()
    providers = p.call("water.inspect", revision=rev)["providers"]
    assert bool(providers)==active
    if active:
        assert {v["owner"] for v in providers.values()}=={"ocean"}
        assert set(providers)=={"water.surface","water.render"}
    base = p.call("water.sample",revision=rev,points=[FIRST])
    assert base["samples"][0]["height"]==-2
    start = request("run.start","begin",revision=rev)
    run = start["run"]
    zero = surface()
    assert zero["samples"][0]["height"]==(0 if active else -2)
    assert surface()==zero
    assert p.call("run.inspect",run=run)["digest"]==start["digest"]
    checkpoint = step(0,TICK//2)
    saved = request("run.snapshot","save",run=run,expectedTick=TICK//2)["snapshot"]
    step(TICK//2,TICK//2-2)
    prior = [surface()["samples"][0]["height"]]
    step(TICK-2,1)
    prior.append(surface()["samples"][0]["height"])
    digest = step(TICK-1,1)
    play = p.call("play.inspect",run=run)
    state = play["state"]
    assert bool(play.get("extensions"))==active
    assert state["tick"]==TICK
    assert math.isclose(state["now"],prior[1],abs_tol=1.e-5), (prior,state)
    assert math.isclose(state["deferred"],prior[0],abs_tol=1.e-5), (prior,state)
    assert math.isclose(state["direct"],prior[0],abs_tol=1.e-5), (prior,state)
    pos = pose()
    points = [FIRST,pos,[0,-20,0],[0,2,0]]
    result = surface(points)
    assert result["samples"][2] is None
    assert result["providers"]==providers
    assert result==gp.mcp(p,"water.query",run=run,points=points)
    scripted = request("script.run","scripted",source='return await call("water.query",ctx.input)',
                       input=dict(run=run,points=points))
    assert scripted["result"]==result
    batch = surface(GRID)
    assert batch["tick"]==TICK
    for s in batch["samples"]:
        assert s["id"]==("ocean" if active else "base")
        assert abs(math.hypot(*s["normal"])-1)<1.e-5 and s["normal"][1]>0
        assert 0<=s["foam"]<=1
        assert all(math.isfinite(v) for v in s["velocity"])
    cost = batch["providerCost"]
    assert cost["queries"]==(256 if active else 0)
    assert cost["fuel"]<16_000_000 and cost["copyBytes"]<=128*1024*1024
    assert p.call("run.inspect",run=run)["digest"]==digest
    request("run.restore","rewind",run=run,expectedTick=TICK,snapshot=saved)
    assert step(TICK//2,TICK//2)==digest
    assert surface(points)==result and pose()==pos and surface(GRID)==batch
    request("run.stop","stop",run=run,expectedTick=TICK)
    return dict(tick=TICK,zero=zero,checkpoint=checkpoint,digest=digest,pose=pos,
                providers=providers,control=result,grid=batch,state=state,
                extensions=play.get("extensions",{}),rewound=True)


def hashed_export(p, rev, tag):
    folder = p.export(rev,tag)
    app = folder / ("app-"+p.build)
    code = (app/"orders.psbc").read_bytes()
    world = json.loads((app/"world.json").read_bytes())
    world["game"]["play"].pop("plugins",None)
    world["game"].pop("packageLock",None)
    scene = json.dumps(world, sort_keys=True, separators=(",",":")).encode()
    return dict(build=p.build,player=gb.sha((app/"player_bg.wasm").read_bytes()),
                source=gb.sha((HERE/"legacy.game.psy").read_bytes()),compiled=gb.sha(code),scene=gb.sha(scene))
def main(out,pin,browser,retain):
    out.mkdir(parents=True,exist_ok=False)
    sdk = gb.cli().parent
    before = gp.fingerprint(sdk,pin)
    gb.write(out/"before.json",before)
    with gb.sandbox() as p:
        rev = scene(p)
        baseline = measure(p,rev,"baseline",False)
        report = gp.load(p,ROOT,rev,{"ocean":sorted(PERMISSIONS)})
        ocean = measure(p,report["revision"],"ocean",True)
        changes = gp.withdraw(p,report,"ocean")
        restored = measure(p,changes["rollback"],"rollback",True)
        removed = measure(p,changes["removed"],"removed",False)
        assert restored==ocean
        assert removed==baseline
        assert abs(baseline["pose"][1]+2)<.2, (baseline["pose"],ocean["pose"],baseline["control"])
        assert ocean["pose"][1]>baseline["pose"][1]+.55
        print("Floating marker (m)",baseline["pose"],"→",ocean["pose"],flush=True)
        print("Live provider, 256 queries",ocean["grid"]["providerCost"],flush=True)
        data = dict(baseline=baseline,ocean=ocean,removed=removed)
        for tag,revision in zip(data,(rev,report["revision"],changes["removed"])):
            data[tag]["export"]=hashed_export(p,revision,tag)
        if retain:
            shutil.copytree(p.root/"dist",out/"dist")
        assert data["baseline"]["export"]["compiled"]==data["removed"]["export"]["compiled"]
        for k in ("player","source","scene"):
            assert len({v["export"][k] for v in data.values()})==1, k
        gb.write(out/"native.json",dict(package=report,changes=changes,points=GRID,scenarios=data))
        if browser:
            subprocess.run(["node",HERE/"operation.mjs",p.root/"dist",out],
                           env={**os.environ,"ENGINE_HOME":str(sdk)},check=True)
    after=gp.fingerprint(sdk,pin)
    gb.write(out/"after.json",after)
    assert before==after
    print("Verified SDK unchanged", pin)


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--pin",default=os.environ.get("PIN"),required="PIN" not in os.environ)
    parser.add_argument("--browser",action="store_true")
    parser.add_argument("--retain-web",action="store_true")
    args=parser.parse_args()
    main(args.output.resolve(),args.pin,args.browser,args.retain_web)
