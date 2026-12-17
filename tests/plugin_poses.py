"""A local procedural character, frozen attachment reads, replay and real browser poses."""
import base64
import json
import math
import os
from pathlib import Path
import shutil
import struct
import subprocess
from engine_fixture import fixture, ROOT, sample
from visual_diagnostics import make_character

HERE=ROOT/"tests"/"fixtures"
OUT=Path(os.environ.get("POSE_PROOF",ROOT/"target/bones-proof")).resolve()
PART="Visual.parts.0.parts.0"

def cook(p):
    c=p.call
    base=c("session.attach")["revision"]
    model=c("models.prepare",base=base,**make_character(),requestKey="model")
    profile=dict(sockets=dict(grip=dict(role="hand.L",offset=[0,-.119,.026],accepts=["prop"])))
    package=c("models.assemble",base=model["revision"],source="unit",id="guide",
              profile=profile,parts={},requestKey="socket")
    rev=package["revision"]
    mesh=c("models.mesh",id="guide",table="nodes",limit=256)
    rows={r["name"]:r for r in mesh["rows"]}
    nodes=[rows[name]["poseKey"] for name in ("wrist.L","socket.grip")]
    return rev,mesh,nodes


def pin(p,rev,mesh):
    edit=dict(base=rev,asset="guide")
    c=p.call
    c("plugin.animation.bind",**edit,meshId="0"*64,dryRun=True,reject="meshId changed")
    assert c("session.attach")["revision"]==rev
    update=c("plugin.animation.bind",**edit,meshId=mesh["meshId"],requestKey="bind")
    info=update["details"]
    assert info["rigId"]==mesh["rigId"] and info["assetKey"]==mesh["assetKey"]
    assert struct.pack("<8I",*info["meshWords"]).hex()==mesh["meshId"]
    assert info["bound"] and not info["active"]
    return update["revision"],info["meshWords"]


def guest(p):
    sdk=p.temp/"sdk"
    sdk.mkdir()
    host=p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    assert host["animation"]["bytes"]==176
    for file,src in host["files"].items():
        assert src==(ROOT/"sdk/simulation"/file).read_text()
        (sdk/file).write_text(src)
    c=p.call("plugin.inspect",sdk="c")["host"]["simulation"]["files"]
    (sdk/"psy_v2.h").write_text(c["psy_v2.h"])
    if shutil.which("clang"):
        subprocess.run(["clang","-x","c","-std=c11","-fsyntax-only","-Werror",
                        "-I",sdk,HERE/"poses.c"],check=True)
    shutil.copyfile(HERE/"poses.rs",p.temp/"guest.rs")
    subprocess.run(["rustc","--target","wasm32-unknown-unknown","--edition","2024",
                   "--crate-type=cdylib","-C","panic=abort","-C","opt-level=s",
                   "-C","link-arg=-zstack-size=65536","-C","strip=symbols",
                   "guest.rs","-o","guest.wasm"],cwd=p.temp,check=True)
    module=(p.temp/"guest.wasm").read_bytes()
    imports=["psy_v2."+i for i in ("frame","get","bone","publish","result")]
    requires={i["name"]:i["requires"] for i in host["imports"]}
    grants=sorted({requires[n] for n in imports})
    assert requires["psy_v2.bone"]=="animation.read"
    params=dict(mesh=dict(type="u32",count=8),nodes=dict(type="u32",count=2),strict=dict(type="u32"))
    matrix=dict(type="f32",count=16)
    results=dict(tick=dict(type="u32"),current=matrix,previous=matrix)
    simulation=dict(systems=["prePhysics","postPhysics"],
        channels={name:dict(maxBytes=528) for name in ("incoming","solved")},
        components=dict(Binding=dict(fields=params)),
        methods=dict(locate=dict(mode="query",params={},results=results)))
    spec=dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
        capabilities=grants,imports=imports,limits=dict(fuel=100000,memoryPages=4,hostCalls=18,outputs=5),
        simulation=simulation)
    return dict(id="observer",manifest=spec,grants=grants,wasm=base64.b64encode(module).decode())

def author(p):
    c=p.call
    rev,mesh,nodes=cook(p)
    rev,words=pin(p,rev,mesh)
    module=guest(p)
    denied=dict(module,grants=[g for g in module["grants"] if g!="animation.read"])
    c("plugin.install",**denied,base=rev,dryRun=True,reject="capability denied: animation.read")
    rev=c("plugin.install",base=rev,requestKey="link",**module)["revision"]
    live=dict(kind="model",asset="guide",clip="wave")
    binding={"observer":{"Binding":dict(mesh=words,nodes=nodes)}}
    scale=[.45,.45,.45]
    ops=[
        dict(op="terrain.configure",value=dict(form="flat",water="dry")),
        dict(op="game.set",field="play.sdk",value={"version":1}),
        dict(op="script.set",id="game",source=(HERE/"poses.psy").read_text()),
        dict(op="create",id="pilot",at=[-.36,.12,.1],components={
             "Body":dict(kind="dynamic",shape=dict(type="sphere",radius=.06),
                         canSleep=False,gravityScale=0,velocity=[.19,.08,.05],angularVelocity=[0,.24,0]),
             "Visual":dict(**live,size=[1.,1.05,1.],translation=[.025,.04,0]),
             "Extensions":binding}),
        dict(op="create",id="nested",parent="pilot",at=[.98,.075,-.03],components={
             "Visual":dict(kind="group",parts=[dict(kind="group",scale=scale,
                parts=[dict(**live,speed=-.67,translation=[.04,.02,0])])])}),
        dict(op="create",id="other",at=[-1.31,0,-.6],components={
             "Visual":dict(kind="model",asset="unit",size=scale)}),
        dict(op="create",id="cube",at=[-2,0,-2],components={"Visual":{"kind":"box"}}),
    ]
    rev=c("scene.patch",ops=ops,base=rev,requestKey="actors")["revision"]
    facts=p.mcp("plugin.animation.inspect",asset="guide",revision=rev)
    assert facts["active"] and facts["binding"]["meshId"]==mesh["meshId"]
    assert facts==c("plugin.animation.inspect",asset="guide",revision=rev)
    assert {(row["entity"],row["part"]) for row in facts["rows"]}=={("pilot","Visual"),("nested",PART)}
    return rev,facts,nodes

def inspect(p,rev):
    c=p.call
    start=c("run.start",revision=rev,seat=0,requestKey="motion")
    run=start["run"]
    ticks={}
    cursor=0
    for t in (1,2,3,17,18,43,44,71,72,95,96,120,121,128):
        result=c("run.step",run=run,ticks=t-cursor,expectedTick=cursor,requestKey=f"advance-{t}")
        assert result["tick"]==t,result
        cursor=t
        frame=c("play.inspect",run=run)
        state=frame["state"]
        assert state["tick"]==t-1 and state["current"][15]==1 and state["previous"][15]==1
        if t-1 in ticks:
            assert state["previous"]==ticks[t-1]["query"]["current"]
        ticks[t]=dict(digest=result["digest"],query=state)
        if t==17:
            snapshot=c("run.snapshot",run=run,expectedTick=t,requestKey="save")["snapshot"]
    assert math.dist(ticks[1]["query"]["current"],ticks[44]["query"]["current"])>.25
    c("run.restore",run=run,snapshot=snapshot,expectedTick=128,requestKey="restore")
    replay=c("run.step",run=run,ticks=111,expectedTick=17,requestKey="replay")
    assert replay["digest"]==ticks[128]["digest"]
    c("run.seek",run=run,tick=43,expectedTick=128,requestKey="seek")
    again=c("run.step",run=run,ticks=85,expectedTick=43,requestKey="again")
    assert again["digest"]==ticks[128]["digest"]
    return run,ticks

def refuse(p,rev):
    c=p.call
    bad=c("scene.patch",base=rev,ops=[dict(op="set",entity="pilot",
          component="Extensions",field="observer.Binding.strict",value=1)],requestKey="strict")
    zero=c("run.start",revision=bad["revision"],seat=0,requestKey="stopped")
    failure=c("run.step",run=zero["run"],expectedTick=0,ticks=1,requestKey="missing")
    assert failure["tick"]==0 and failure["digest"]==zero["digest"] and "status 7" in failure["error"],failure
    return failure["error"]


def test():
    with fixture("bone-test") as (p,browser):
        rev,facts,nodes=author(p)
        print("Rig pin",facts["binding"]["meshId"],"nodes",nodes,flush=True)
        run,rows=inspect(p,rev)
        proof=dict(bindings=facts,nodes=nodes,samples=rows)
        print("Matched tick 128 snapshot and seek",rows[128]["digest"],flush=True)
        if p.client:
            p.export(rev)
            proof["compare"]=p.compare(run)
            print(proof["compare"][-108:],flush=True)
        proof["refusal"]=refuse(p,rev)
        OUT.mkdir(parents=True,exist_ok=True)
        (OUT/"native.json").write_text(json.dumps(proof,indent=2))
        if browser:
            print(p.node("plugin_poses.mjs",p.base,OUT))
        print("Atomic refusal",proof["refusal"])


if __name__=="__main__":
    test()
