"""Run the compiled simulation through public project and probe operations.
The native fixture emits pinned C-layout plans, checkpoints and channel rows.
"""
from pathlib import Path
import base64, json, os, shutil, subprocess, sys
HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[2]
SDK = Path(os.environ["VFX_SDK"]).resolve() if os.environ.get("VFX_SDK") else ROOT
if SDK != ROOT:
    import hashlib
    assert hashlib.sha256((SDK/"sdk.json").read_bytes()).hexdigest() == os.environ["VFX_SDK_SHA256"]
sys.path.insert(0,str(SDK/"tests/plugins"))
from engine_fixture import fixture

def key(s):
    value=2166136261
    for b in s.encode():
        value=((value^b)*16777619)&0xffffffff
    return value

def b3_tool(out):
    if exe:=shutil.which("b3sum"):
        return lambda p: subprocess.check_output([exe,"--no-names",p],text=True).strip()
    deps=ROOT/"target/debug/deps"
    library=max(deps.glob("libblake3-*.rlib"),key=lambda p:p.stat().st_mtime)
    exe=out/"b3"
    subprocess.run(["rustc","--edition","2024","-L",f"dependency={deps}","--extern",f"blake3={library}","-","-o",exe],
       input='fn main(){let p=std::env::args().nth(1).unwrap();println!("{}",blake3::hash(&std::fs::read(p).unwrap()))}',text=True,check=True)
    return lambda p:subprocess.check_output([exe,p],text=True).strip()

def build(out):
    run=subprocess.run
    run(["rustc","--edition","2024","--test","-C","opt-level=2",HERE/"tests/reference.rs","-o",out/"reference"],check=True)
    run([out/"reference"],env=dict(os.environ,VFX_SIM_TRACE=str(out),RUST_MIN_STACK="8388608"),check=True)
    if package := os.environ.get("VFX_PACKAGE"):
        shutil.copyfile(Path(package)/"bin/guest.wasm", out/"guest.wasm")
        return
    run(["rustc","--edition","2024","--crate-type=cdylib","--target","wasm32-unknown-unknown",
        "-C","opt-level=3","-C","panic=abort","-C","link-arg=-zstack-size=65536",
        "-C","strip=symbols",HERE/"guest.rs","-o",out/"guest.wasm"],check=True)

def encode(path):
    return base64.b64encode(path.read_bytes()).decode()
def call(at,method,**args):
    return dict(tick=at,method=method,args=args)
def install(p,out):
    op=p.call
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                  **json.loads((HERE/"manifest.json").read_text()))
    base=op("session.attach")["revision"]
    base=op("plugin.install",base=base,id="vfx",manifest=manifest,wasm=encode(out/"guest.wasm"),
             grants=manifest["capabilities"],requestKey="install")["revision"]
    meta=op("plugin.inspect",id="vfx")["plugins"][0]
    assert op("plugin.run",id="vfx",case=dict(ticks=1))["report"]["tick"]==1
    return base,meta["digest"]

def configure_input(p,base,out,name,module,digest):
    source=out/f"{name}.plan"
    entry=dict(version=1,module=module,digest=digest(source),data=encode(source))
    return p.call("scene.patch",base=base,ops=[dict(op="game.set",field="play.pluginInputs",value={"vfx":entry})],
                  requestKey=f"plan-{name}")["revision"]

def probe(p,out):
    digest=b3_tool(out)
    op=p.call
    base,module=install(p,out)
    print(json.dumps(dict(case="module",digest=module,bytes=(out/"guest.wasm").stat().st_size)),flush=True)
    def configure(name):
        nonlocal base
        base=configure_input(p,base,out,name,module,digest)
    for cap in (384,64):
        configure(f"falls-{cap}")
        calls=[call(1,"play",request=1),call(1,"set",handle=257,param=key("flow"),value=[2,0,0,0]),
               call(80,"stats",emitter=key("spray")),call(80,"particle",emitter=key("drops"),index=0)]
        for ticks in (80,240):
            case=dict(ticks=ticks,calls=calls)
            result=op("plugin.run",id="vfx",case=case)["report"]
            c=result["channels"]["particles"]
            actual=c["digest"]
            expected=digest(out/f"falls-{cap}-{ticks}.channel")
            print(json.dumps(dict(cap=cap,ticks=ticks,guest=result["fuel"],post=result["hooks"][-1]["postPhysics"],
                costs=[v["cost"]["fuel"]for v in result["methods"]],bytes=c["bytes"],channel=actual,expected=expected,
                state=result.get("stateDigest"),stateExpected=digest(out/f"falls-{cap}-{ticks}.state"))),flush=True)
            assert actual==expected
            assert all(row["result"]["status"]==1 for row in result["methods"])
            assert result["methods"][0]["result"]["handle"]==257
            assert result["methods"][2]["result"]["live"]==min(288,cap)
            assert result["stateDigest"]==digest(out/f"falls-{cap}-{ticks}.state")

    configure("overrides")
    one=dict(request=7,count=1,params=[key("flow"),0,0,0],values=[[2,0,0,0]]+[[0]*4]*3)
    calls=[call(1,"playSet",**dict(one,count=2)),call(1,"receipt",request=7),
           call(1,"playSet",**one),call(1,"value",handle=257,param=key("flow")),
           call(1,"playSet",**dict(one,values=[[0]*4]*4))]
    for req,n in [(8,256),(9,200),(10,10)]:
        calls.append(call(1,"burst",handle=257,request=req,emitter=key("spray"),count=n))
    calls.extend(call(2,"receipt",request=r) for r in [8,9,10])
    calls.extend([call(2,"stats",emitter=key("drops")),call(2,"value",handle=257,param=key("flow"))])
    result=op("plugin.run",id="vfx",case=dict(ticks=2,calls=calls))["report"]
    rows=[x["result"] for x in result["methods"]]
    assert [x["status"] for x in rows]==[4,5,1,1,2,7,7,7,1,8,6,1,1],rows
    assert rows[2]["handle"]==257 and rows[3]["target"]==rows[3]["value"]==rows[-1]["value"]==[2,0,0,0],rows
    assert rows[-2]["admitted"]==2 and rows[9]["admitted"]==128 and rows[9]["dropped"]==72
    print(json.dumps(dict(case="overrides",firstFrame=rows[-2]["admitted"],partial=rows[9],
                          statuses=[x["status"] for x in rows])),flush=True)
    configure("quality")
    calls=[call(1,"play",request=3,seed=123)]
    t=1
    steps=[50,31,24,34,40,0,2,70]
    for pixels in steps:
        calls.extend([call(t,"quality",handle=257,pixels=pixels),call(t,"inspect",handle=257)])
        t+=12
        if pixels==0:
            calls.append(call(t,"burst",handle=257,request=33,emitter=key("source"),count=3))
            t+=1
    result=op("plugin.run",id="vfx",case=dict(ticks=t-1,calls=calls))["report"]
    rows=[m["result"] for m in result["methods"] if "qualityScale" in m["result"]]
    rates=[r["qualityScale"] for r in rows]
    assert rates==[1,1,.5,.5,1,0,.25,1],rows
    assert result["stateDigest"]==digest(out/"quality.state")
    print(json.dumps(dict(case="quality",ticks=t-1,pixels=steps,scale=rates,changes=rows[-1]["qualityChanges"],
                          qualityDropped=rows[-1]["qualityDropped"],state=result["stateDigest"])),flush=True)
    configure("water")
    calls=[call(1,"play",request=1),call(1,"set",handle=257,param=key("flow"),value=[2,0,0,0])]
    for t in range(1,82):
        calls.append(call(t,"surface",handle=257,tick=t-1,point=[0,(t-1)/100,0],normal=[0,1,0],
                          velocity=[0,0.6,0],wet=True))
    calls.append(call(81,"stats",emitter=key("drops")))
    w=op("plugin.run",id="vfx",case=dict(ticks=81,calls=calls))["report"]
    a=w["methods"][-1]["result"]
    assert a["firstContacts"]>0 and a["surfaceMisses"]==0 and a["lastContact"][1]>0.75
    assert w["stateDigest"]==digest(out/"water.state")
    assert w["channels"]["particles"]["digest"]==digest(out/"water.channel")
    print(json.dumps(dict(case="movingWater",tick=w["tick"],surface=a["lastContact"][1],
                          contacts=a["contacts"],fuel=w["fuel"],state=w["stateDigest"])),flush=True)

    base=live_water(p,base)
    configure("full")
    burst=call(1,"burst",handle=257,request=22,emitter=key("source"),count=2048)
    calls=[call(1,"play",request=3,seed=123),burst,burst,
           call(2,"stats",emitter=key("source")),call(2,"inspect",handle=257)]
    report=op("plugin.run",id="vfx",case=dict(ticks=2,calls=calls))["report"]
    assert [m["result"]["status"] for m in report["methods"]]==[1,7,2,1,1]
    assert report["channels"]["particles"]["bytes"]==2048*64
    assert report["channels"]["extras"]["bytes"]==2048*16
    assert report["methods"][-1]["result"]["live"]==2048
    print(json.dumps(dict(case="full",live=2048,peakFuel=max(x["postPhysics"]["fuel"] for x in report["hooks"]))),flush=True)
    configure("events")
    calls=[call(1,"play",request=3,seed=123),call(1,"burst",handle=257,request=4,emitter=key("source"),count=512),
           call(2,"stats",emitter=key("child")),call(3,"stats",emitter=key("child"))]
    report=op("plugin.run",id="vfx",case=dict(ticks=3,calls=calls))["report"]
    q,b=[x["result"] for x in report["methods"][2:]]
    assert (q["queued"],q["queueDropped"],q["live"])==(2048,2048,0)
    assert (b["delivered"],b["live"],b["dropped"])==(2048,1536,512)
    print(json.dumps(dict(case="events",live=b["live"],queueDropped=q["queueDropped"],
                          dropped=b["dropped"],peakFuel=max(x["postPhysics"]["fuel"] for x in report["hooks"]))),flush=True)

def live_water(p,base):
    op=p.call
    waves=[dict(direction=[1,.35],amplitude=.16,wavelength=5.8,speed=1.3)]
    pool=dict(id="surface",kind="lake",center=[0,0],radius=[20,20],height=0,waves=waves)
    scene=dict(form="void",water="dry",hydrology={"bodies":[pool]})
    layers=[dict(op="game.set",field="play.sdk",value={"version":1}),
            dict(op="terrain.configure",value=scene),
            dict(op="script.set",id="game",source=(HERE/"tests/water.psy").read_text())]
    rev=op("scene.patch",base=base,ops=layers,requestKey="water-scene")["revision"]
    run=op("run.start",revision=rev,seat=0,requestKey="water-run")["run"]
    def step(a,b,name):
        result=op("run.step",run=run,ticks=b-a,expectedTick=a,requestKey=name)
        assert result["tick"]==b,result
        return result["digest"]
    step(0,76,"paused")
    checkpoint=op("run.snapshot",run=run,expectedTick=76,requestKey="checkpoint")["snapshot"]
    digest=step(76,120,"through")
    game=op("play.inspect",run=run)
    state=game["state"]
    assert state["missing"]==0 and state["contacts"]>120,state
    assert state["maxImpact"]-state["minImpact"]>.09,state
    assert state["maxHeight"]-state["minHeight"]>.09,state
    assert state["once"]==7 and state["duplicate"]==2
    assert state["pausedTicks"]==72 and state["resumedTicks"]==73,state
    assert state["sampleTick"]==118 and state["observed"]==119,state
    channels=game["extensions"]["vfx"]["channels"]
    assert channels["veils"]["used"]==96 and channels["particles"]["used"]==4*channels["extras"]["used"]
    op("run.restore",run=run,snapshot=checkpoint,expectedTick=120,requestKey="restore")
    assert step(76,120,"again")==digest
    print(json.dumps(dict(case="coreWater",restore=76,tick=120,state=state,digest=digest)),flush=True)
    if p.client:
        p.export(rev)
        subprocess.run(["node",HERE/"tests/replay.mjs",p.base,digest],check=True)
    # Preserve the new revision for subsequent configuration cases.
    return rev

if __name__=="__main__":
    with fixture("vfx-sim") as (p, _):
        out=Path(os.environ.get("VFX_SIM_OUT",p.temp)).resolve()
        out.mkdir(parents=True,exist_ok=True)
        build(out)
        cook=[Path(os.environ["VFX_PACKAGE"])/"bin/cook.wasm"] if os.environ.get("VFX_PACKAGE") else []
        subprocess.run(["node",HERE/"tests/check.mjs",out,*cook],check=True)
        probe(p,out)
        from moving import moving
        with fixture("vfx-motion") as (pilot,_):
            moving(pilot,out)

