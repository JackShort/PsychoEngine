"""Build a dependency-free Rust guest using public SDK files and a blank project."""
import base64
from copy import deepcopy
import json
import math
import os
from pathlib import Path
import shutil
import struct
import subprocess
from engine_fixture import ROOT, fixture, sample as snippet
from extensions_header import header

HERE = Path(__file__).parent / "fixtures"
NAME = "springs"
ENV = dict(wind=0.25, rain=0.2, atmosphere={"volumes":[{
    "id":"low","kind":"cloud","center":[0,1,0],"radii":[8,5,8],"density":0.08,
    "erosion":0,"velocity":[0,0,0.02]
}]})
TERRAIN = dict(form="flat", water="dry")


def fields(**names):
    return {k:dict(type=v) for k,v in names.items()}


def author_guest(p):
    public = p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    assert public["abi"] == 2 and public["phases"] == {"prePhysics":1,"postPhysics":2,"animation":3}
    sdk = p.temp/"sdk"
    sdk.mkdir()
    for name in ("mod.rs","types.rs"):
        src = public["files"][name]
        assert src == (ROOT/"sdk/simulation"/name).read_text()
        (sdk/name).write_text(src)
    c = p.call("plugin.inspect",sdk="c")["host"]["simulation"]["files"]
    assert c["psy_v2.h"] == header()
    (sdk/"psy_v2.h").write_text(c["psy_v2.h"])
    if shutil.which("clang"):
        subprocess.run(["clang","-x","c","-std=c11","-fsyntax-only","-Werror","psy_v2.h"],
                       cwd=sdk,check=True)
    def compile_guest(src):
        (p.temp/"guest.rs").write_text(src)
        subprocess.run(["rustc","--target","wasm32-unknown-unknown","--edition","2024",
                        "--crate-type=cdylib","-C","panic=abort","-C","opt-level=s",
                        "-C","link-arg=-zstack-size=65536","-C","strip=symbols",
                        "guest.rs","-o","guest.wasm"],cwd=p.temp,check=True)
        return (p.temp/"guest.wasm").read_bytes()

    # Keep the documented minimal guest executable alongside the larger solver.
    quick = compile_guest(snippet("simulation-extensions","rust"))
    info = json.loads(snippet("simulation-extensions","json"))
    base = p.call("session.attach")["revision"]
    rev = p.call("plugin.install",id="meter",base=base,manifest=info,
                 wasm=base64.b64encode(quick).decode(),grants=["channel.write"],
                 requestKey="example")["revision"]
    packet = p.call("plugin.run",id="meter",case={"ticks":5})["report"]["channels"]["counter"]
    assert packet["preview"] == [5,0,0,0] and packet["tick"]==5
    p.call("plugin.remove",base=rev,id="meter",requestKey="remove")
    module = compile_guest((HERE/"extensions.rs").read_text())
    used = "frame seed members get set pose body bodies mesh contacts apply surface weather cast param result publish channel".split()
    imports = ["psy_v2."+n for n in used]
    mapping = {row["name"]:row["requires"] for row in public["imports"]}
    grants = sorted({mapping[n] for n in imports})
    corners = [[-.55,-.18,-.32],[-.55,-.18,.32],[.55,-.18,-.32],[.55,-.18,.32]]
    mount = dict(rest=dict(type="f32",min=.25,max=3,default=.85),
                 probes=dict(type="vec3",count=4,default=corners),
                 loads=dict(type="f32",count=4,min=0,max=640))
    link = dict(peer=dict(type="entity"),length=dict(type="f32",min=.5,max=6),error=dict(type="f32"))
    sample = fields(height="f32",normal="vec3",wind="f32",rain="f32",cloud="f32",gain="f32",
                    frames="u32",world="u32",events="u32",probes="u32",priorBytes="u32")
    methods = dict(sample=dict(mode="query",params=fields(point="vec3"),results=sample),
                   tune=dict(mode="command",params={"gain":dict(type="f32",min=.2,max=3)},
                             results=fields(accepted="f32")))
    simulation = dict(
        stateBytes=24, systems=["prePhysics","postPhysics"], methods=methods,
        components=dict(Mount={"fields":mount},Link={"fields":link}),
        channels={"signals":{"maxBytes":512}})
    manifest = dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                    limits=dict(memoryPages=4,hostCalls=512,outputs=96,fuel=200000),
                    imports=imports,capabilities=grants,simulation=simulation)
    return dict(id=NAME,manifest=manifest,grants=grants,wasm=base64.b64encode(module).decode())


def scene():
    hull = dict(kind="dynamic",shape={"type":"box","halfExtents":[.66,.18,.44]},
                mass=16,canSleep=False,layer=1)
    mesh = dict(type="mesh",vertices=[[-4,0,-2],[-4,0,2],[0,0,-2],[0,0,2]],
                triangles=[[0,1,2],[2,1,3]])
    return [
        dict(id="east",at=[1.35,1.9,0],body=hull,components=dict(Mount={})),
        dict(id="west",at=[-1.35,1.7,0],body=hull,components=dict(Mount={},
             Link=dict(peer="east",length=2.4))),
        dict(id="pad",at=[0,.24,0],body=dict(kind="static",shape=mesh,layer=2)),
        dict(id="trigger",at=[0,1,0],body=dict(kind="static",sensor=True,
             shape={"type":"box","halfExtents":[3,.4,1]},layer=4)),
    ]


def preview(p, installation):
    c = p.call
    base = c("session.attach")["revision"]
    denied = dict(installation, grants=[x for x in installation["grants"] if x!="body.actuate"])
    c("plugin.install",**denied,base=base,dryRun=True,reject="capability denied: body.actuate")
    c("plugin.install",**installation,base=base,dryRun=True)
    assert c("session.attach")["revision"]==base
    rev = c("plugin.install",**installation,base=base,requestKey="module")["revision"]
    metadata = c("plugin.inspect",id=NAME,sdk="typescript")
    types = metadata["host"]["simulation"]["files"]["extensions.d.ts"]
    assert '"sample"(args?' in types and '"tune"(key:string' in types
    assert 'extension(id:"springs")' in types and 'component:"Link"' in types
    digest = metadata["plugins"][0]["digest"]
    case = dict(ticks=122,seed=8,terrain=TERRAIN,environment=ENV,entities=scene(),
                calls=[dict(tick=1,method="sample",args=dict(point=[0,1,0])),
                       dict(tick=34,method="tune",args=dict(gain=1.25)),
                       dict(tick=122,method="sample",args=dict(point=[0,1,0]))])
    bad = deepcopy(case)
    bad["entities"][1]["components"]["Link"]["peer"]="missing"
    c("plugin.run",id=NAME,case=bad,reject="unresolved entity missing")
    bad["entities"][1]["components"]["Link"]["peer"]="east"
    bad["entities"][1]["components"]["Link"]["length"]=0
    c("plugin.run",id=NAME,case=bad,reject="outside finite field bounds")
    bad = deepcopy(case)
    bad["entities"][0]["components"]["Mount"]["loads"]=[1]
    c("plugin.run",id=NAME,case=bad,reject="expected")
    result = p.mcp("plugin.run",id=NAME,case=case)["report"]
    assert result==c("plugin.run",id=NAME,case=case)["report"]
    assert result["stateBytes"]==24 and result["tick"]==case["ticks"]
    first, tune, last = [v["result"] for v in result["methods"]]
    assert first["frames"]==0 and first["gain"]==1 and first["cloud"]>0
    assert last["gain"]==tune["accepted"]==1.25 and last["wind"]==.25
    assert last["frames"]==121 and last["probes"]==121*8 and last["world"]==8
    assert last["events"]>0 and last["priorBytes"]==64
    assert abs(last["rain"]-.2)<1e-5
    channel=result["channels"]["signals"]
    assert channel["used"]==64 and channel["tick"]==122 and len(channel["revision"])==64
    packet=struct.unpack("<16f",bytes(channel["preview"]))
    assert packet[3]==packet[11]==122 and packet[7]==packet[15]==1.25
    positions = {k:v["body"]["translation"] for k,v in result["entities"].items()}
    assert math.dist(packet[:3],positions["east"])<1e-4
    assert math.dist(packet[8:11],positions["west"])<1e-4
    assert .89<positions["east"][1]<1.01 and 1.14<positions["west"][1]<1.25,positions
    assert abs(math.dist(positions["east"],positions["west"])-2.4)<.005,positions
    for k in ("east","west"):
        loads=result["entities"][k]["components"]["Mount"]["loads"]
        assert all(25<x<55 for x in loads),loads
    return rev,dict(wasm=digest,case=result["digest"],positions=positions,
                    readout=last,fuel=result["fuel"],hook=result["hooks"][-1])


def author(p,base):
    c=p.call
    watch=dict(script="watch",plugins=[NAME])
    layers=[
        dict(op="game.set",field="play.sdk",value={"version":1,"behaviors":{"watch":watch}}),
        dict(op="game.set",field="environment",value=ENV),
        dict(op="terrain.configure",value=TERRAIN),
        dict(op="script.set",id="game",source=(HERE/"extensions.psy").read_text()),
        dict(op="script.set",id="watch",source=(HERE/"extensions_watch.psy").read_text()),
    ]
    for actor in scene():
        attrs={"Body":actor["body"]}
        if actor["id"]=="east":
            attrs["Driver"]={"bindings":{"adjust":{"module":"watch"}}}
        if actor.get("components"):
            attrs["Extensions"]={NAME:actor["components"]}
            attrs["Visual"]=dict(kind="box",size=[1.32,.36,.88],
                                 color="#E5AC3F" if actor["id"]=="east" else "#106D99")
        if actor["id"]=="pad":
            attrs["Visual"]=dict(kind="mesh",positions=actor["body"]["shape"]["vertices"],
                                 indices=[0,1,2,2,1,3],color="#89B499")
        layers.append(dict(op="create",id=actor["id"],at=actor["at"],components=attrs))
    layers.extend([
        dict(op="set",entity="camera",component="Transform",field="translation",value=[2,4,7]),
        dict(op="set",entity="camera",component="Camera",field="target",value=[0,1,0]),
    ])
    rev=c("scene.patch",base=base,ops=layers,requestKey="prepare")["revision"]
    c("plugin.remove",id=NAME,base=rev,dryRun=True,reject="uninstalled plugin")
    c("scene.patch",base=rev,dryRun=True,reject="outside finite field bounds",
      ops=[dict(op="set",entity="east",component="Extensions",field="springs.Mount.rest",value=-1)])
    return rev

def live(p,rev):
    c=p.call
    run=c("run.start",revision=rev,seat=0,requestKey="live")["run"]
    digests={}
    def step(start,end,key):
        result=c("run.step",run=run,ticks=end-start,expectedTick=start,requestKey=key)
        assert result["tick"]==end,result.get("error",result)
        assert digests.setdefault(end,result["digest"])==result["digest"]
        game=c("play.inspect",run=run)
        ext=game["extensions"][NAME]
        assert ext["records"]==3 and ext["entities"]==2 and ext["stateBytes"]==24
        packet=ext["channels"]["signals"]
        assert packet["tick"]==end and packet["used"]==64 and len(packet["revision"])==64
        state=game["state"]
        assert state["ids"]==["east","west"] and state["peer"]=="east"
        assert state["proof"]["frames"]==end-1 and state["proof"]["probes"]==(end-1)*8
        return game
    before=step(0,34,"submit")
    assert before["state"]["proof"]["gain"]==1
    prior=step(34,35,"ack")
    assert prior["state"]["proof"]["gain"]==1.25 and prior["state"]["rest"]<.86
    actor=p.mcp("play.actors",run=run,id="east",fields=["extensions"])["rows"][0]
    assert actor["id"]=="east" and actor["extensions"][NAME]["Mount"]["rest"]>.94
    step(35,121,"through")
    snap=c("run.snapshot",run=run,expectedTick=121,requestKey="snapshot")["snapshot"]
    game=step(121,180,"finish")
    c("run.restore",run=run,snapshot=snap,expectedTick=180,requestKey="restore")
    assert step(121,180,"repeat")==game
    proof=game["state"]["proof"]
    assert proof["events"]>0 and proof["priorBytes"]==64 and proof["wind"]==-.125
    assert abs(game["state"]["error"])<.006
    return run,dict(state=game["state"],guest=game["extensions"][NAME],digest=digests[180])


if __name__=="__main__":
    with fixture("extensions") as (project, browser):
        args=author_guest(project)
        rev, report=preview(project,args)
        rev=author(project,rev)
        run,report["live"]=live(project,rev)
        if project.client:
            project.export(rev)
            report["build"]=project.build
            report["ledger"]=project.compare(run)
            report["portable"]=json.loads(project.node("extensions.mjs",project.base,report["live"]["digest"]))
        folder=os.environ.get("EXTENSIONS_PROOF")
        if browser:
            report["browser"]=json.loads(project.node("extensions_browser.mjs",project.dist,folder or ""))
        if folder:
            Path(folder).mkdir(exist_ok=True,parents=True)
            (Path(folder)/"report.json").write_text(json.dumps(report,indent=2,sort_keys=True))
        print(json.dumps(report,sort_keys=True))
