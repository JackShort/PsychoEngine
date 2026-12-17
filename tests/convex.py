"""Solid collision, topology, automatic mass frames, guest casts and portable replay."""
import base64
import hashlib
import json
import math
import shutil
import subprocess

from engine_fixture import fixture, sample


tetra = json.loads(sample("convex", "json"))["items"][0]
vertices = [[-1,-1,-1],[1,-1,-1],[-1,1,-1],[-1,-1,1],[1,-1,1],[-1,1,1]]
wedge = dict(type="convex", vertices=vertices,
             triangles=[[0,2,1],[3,4,5],[0,1,4],[0,4,3],[1,2,5],[1,5,4],[2,0,3],[2,3,5]])
pair = [9,1,0]
control = [-8,1,0]


def install(p,doc='convex'):
    sdk = p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    assert sdk["convex"]["shape"] == 5
    header = p.call("plugin.inspect",sdk="c")["host"]["simulation"]["files"]["psy_v2.h"]
    assert "#define PSY_CONVEX 5u" in header
    if doc=="compound":
        assert sdk["compound"]["shape"]==6 and "#define PSY_COMPOUND 6u" in header
        if shutil.which("clang"):
            (p.temp/"psy_v2.h").write_text(header)
            subprocess.run(["clang","-std=c11","-Werror","-ffreestanding","-fsyntax-only","-x","c","-"],
                           cwd=p.temp,check=True,input=sample(doc,"c"),text=True)
    (p.temp / "sdk").mkdir()
    for name in ("types.rs","mod.rs"):
        (p.temp / "sdk" / name).write_text(sdk["files"][name])
    (p.temp / "guest.rs").write_text(sample(doc,"rust"))
    subprocess.run(["rustc","--edition","2024","--target","wasm32-unknown-unknown",
                    "--crate-type=cdylib","-C","opt-level=s","-C","link-arg=-zstack-size=65536",
                    "-C","panic=abort","-C","strip=symbols","guest.rs","-o","guest.wasm"],
                   cwd=p.temp,check=True)
    guest = (p.temp / "guest.wasm").read_bytes()
    caps = ["body.read","body.mesh","body.mass","scene.query","method.write","time.tick"]
    imports = ["body","mesh","mass_frame","set_mass_frame","frame","result","cast"]
    results = {name:dict(type=t) for name,t in dict(mass="f32",distance="f32",axes="quat",moments="vec3").items()}
    sim = dict(systems=["prePhysics"],systemFuel={"prePhysics":24000},
               methods=dict(measure=dict(mode="query",fuel=40000,results=results)),
               components=dict(ShapeReader=dict(fields={})))
    manifest = dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                    limits=dict(memoryPages=4,fuel=2500000,hostCalls=32,outputs=6),
                    capabilities=caps,imports=["psy_v2."+x for x in imports],simulation=sim)
    args = dict(base=p.call("session.attach")["revision"],id="solids",manifest=manifest,
                wasm=base64.b64encode(guest).decode())
    p.call("plugin.install",**args,dryRun=True,grants=[c for c in caps if c!="body.mesh"],
           reject="capability denied: body.mesh")
    revision=p.call("plugin.install",**args,requestKey="geometry",grants=caps)["revision"]
    return revision,hashlib.sha256(guest).hexdigest()


def source_entities():
    return [
        dict(id="sample",at=[4,1,0],body=dict(kind="dynamic",terrain=False,gravityScale=0,**tetra),
             components={"ShapeReader":{}}),
        dict(id="ramp",at=[0,0,0],body=dict(kind="static",terrain=False,shape=wedge))
    ]


def check_guest(p,frame):
    case=dict(ticks=4,entities=source_entities(),
              calls=[dict(method="measure",tick=i) for i in [1,4]])
    report=p.call("plugin.run",id="solids",case=case)["report"]
    first,after=[row["result"] for row in report["methods"]]
    assert first["mass"]==5 and after["mass"]==6
    assert first["axes"]==frame["inertiaOrientation"]
    assert first["moments"]==frame["inertia"]
    assert math.dist(after["moments"],[x*1.2 for x in first["moments"]])<1e-5
    assert abs(first["distance"]-3)<1e-6 and first["distance"]==after["distance"]
    return after


def fit(p,rev):
    desc=json.loads(subprocess.check_output([p.binary,"describe",json.dumps(dict(name="geometry.convex"))],
                                            text=True,env=p.env))
    assert desc["examples"] and "centroid" in desc["summary"]
    info=p.mcp("geometry.convex",revision=rev,items=[tetra])["rows"][0]
    assert info["faces"]==4 and info["edges"]==6
    assert info["volume"]==4 and info["centroid"]==[.5,.75,1]
    assert info["frame"]["centerOfMass"]==[0,0,0]
    assert info["centered"]["centerOfMass"]==info["centroid"]
    assert abs(info["frame"]["tensor"][1][0]+1.5)<1e-9
    broken=dict(tetra["shape"],triangles=tetra["shape"]["triangles"][:-1])
    p.call("geometry.convex",revision=rev,items=[dict(shape=broken)],reject="Convex")
    p.call("scene.patch",base=rev,dryRun=True,reject="Convex",ops=[
        dict(op="create",id="open",components=dict(Body=dict(shape=broken)))])
    # Exact fit accepts a point cloud independently of point order.
    points=[[x+15,y,z] for x,y,z in tetra["shape"]["vertices"]]
    source=dict(mesh=dict(positions=points),settings=dict(kind="convex"))
    rows=p.mcp("geometry.collision",revision=rev,buffers=True,items=[
        source,dict(source,mesh=dict(positions=points[::-1])),
        dict(source,settings=dict(kind="hull"))])["rows"]
    assert rows[0]["digest"]==rows[1]["digest"]
    assert rows[0]["shapes"][0]["shape"]["type"]=="convex"
    assert rows[2]["shapes"][0]["shape"]["type"]=="mesh"
    assert abs(rows[0]["volume"]-4)<1e-8
    source["body"]=dict(kind="dynamic",terrain=False,gravityScale=0)
    rev=p.call("geometry.fit",base=rev,id="generated",recipe=source,requestKey="cook")["revision"]
    return rev,info


def author(p,rev):
    ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
         dict(op="game.set",field="play.sdk",value=dict(version=1)),
         dict(op="script.set",id="game",source=sample("convex","js"))]
    entities=source_entities()
    for sign,name in [(1,"left"),(-1,"right")]:
        shape=dict(wedge,vertices=[[sign*x,sign*y,z] for x,y,z in vertices])
        entities.append(dict(id=name,at=pair,body=dict(kind="dynamic",terrain=False,gravityScale=0,
                             centerOfMass=[-sign/3,-sign/3,0],shape=shape)))
        # Same initial geometry bounds, replaced by full boxes for the control.
        entities.append(dict(id=name+"Box",at=control,body=dict(kind="dynamic",terrain=False,
                             gravityScale=0,shape=dict(type="box",halfExtents=[1,1,1]))))
    beam=dict(type="convex",vertices=[[-1.6,-.02,-.02],[1.6,-.02,-.02],[1.6,.02,-.02],[-1.6,.02,-.02],
              [-1.6,-.02,.02],[1.6,-.02,.02],[1.6,.02,.02],[-1.6,.02,.02]],
              triangles=[[0,2,1],[0,3,2],[4,5,6],[4,6,7],[0,1,5],[0,5,4],
                         [3,7,6],[3,6,2],[0,4,7],[0,7,3],[1,2,6],[1,6,5]])
    entities.append(dict(id="rotor",at=[-14,2,0],body=dict(kind="kinematic",terrain=False,ccd=True,shape=beam)))
    # θ=22.5°. Neither endpoint nor the fixed tick's half-step is inside.
    point=[-14+1.35*math.cos(math.pi/8),2,-1.35*math.sin(math.pi/8)]
    entities.append(dict(id="crossing",at=point,body=dict(kind="static",sensor=True,terrain=False,
                          shape=dict(type="sphere",radius=.04))))
    for e in entities:
        shape=e["body"]["shape"]
        attrs=dict(Driver={},Body=e["body"])
        if "components" in e:
            attrs["Extensions"]={"solids":e["components"]}
        if shape["type"]=="convex":
            attrs["Visual"]=dict(kind="mesh",positions=shape["vertices"],
                                 indices=sum(shape["triangles"],[]),
                                 color="#2e7578" if e["id"] in ["ramp","left"] else "#e4b974")
        ops.append(dict(op="create",id=e["id"],at=e["at"],components=attrs))
    return p.call("scene.patch",base=rev,ops=ops,requestKey="scene")["revision"]


def verify(p,browser):
    revision,guest=install(p)
    rev,info=fit(p,revision)
    after=check_guest(p,info["frame"])
    revision=author(p,rev)
    run=p.call("run.start",revision=revision,requestKey="start")["run"]
    sweep=dict(type="sweep",shape=tetra["shape"],translation=[0,3,0],
               displacement=[0,-5,0],filter=dict(ignore="sample"))
    clear=dict(type="overlap",shape=dict(type="sphere",radius=.05),translation=[.8,.8,0])
    ray=dict(type="ray",origin=[.25,3,0],direction=[0,-1,0],distance=8)
    blocked=dict(clear,shape=tetra["shape"],translation=[-.2,-.2,0])
    queries=[sweep,clear,ray,blocked]
    authored=p.mcp("geometry.query",revision=revision,items=queries)["rows"]
    actual=[p.call("physics.query",run=run,query=q)["hits"] for q in queries]
    assert [x["hits"] for x in authored]==actual
    assert actual[0][0]["id"]=="ramp" and abs(actual[0][0]["distance"]-3)<1e-5
    assert not actual[1] and abs(actual[2][0]["distance"]-3.25)<1e-5
    assert actual[3][0]["penetration"]>.1
    def actor(name,fields):
        return p.call("play.actors",run=run,id=name,fields=fields)["rows"][0]

    def step(a,b,key):
        advanced=p.call("run.step",run=run,expectedTick=a,ticks=b-a,requestKey=key)
        assert advanced["tick"]==b and not advanced.get("error"),advanced
        return advanced["digest"]

    def drift(name,origin):
        return math.dist(actor(name,["translation"])["translation"],origin)

    ticks=[1,2,3,4,6,7,12,13,32,60]
    phases={}
    marks={}
    at=0
    for tick in ticks:
        marks[tick]=step(at,tick,"tick"+str(tick))
        at=tick
        if tick==2:
            snap=p.call("run.snapshot",run=run,expectedTick=tick,requestKey="snap")["snapshot"]
        if tick==4:
            body=actor("sample",["mass","inertia","inertiaOrientation","centerOfMass","autoInertia","angularVelocity"])
            assert body["autoInertia"] and body["mass"]==6
            assert body["inertia"]==after["moments"]
            assert body["inertiaOrientation"]==after["axes"]
            assert body["centerOfMass"]==[0,0,0] and math.hypot(*body["angularVelocity"])>.02
            observed=p.call("play.inspect",run=run)["state"]
            assert observed["first"]=="ramp" and abs(observed["distance"]-3)<1e-5
            assert observed["corner"]==0 and observed["guest"]["mass"]==6
            assert abs(observed["guest"]["distance"]-3)<1e-5
        if tick in (6,7):
            contacts=p.call("play.inspect",run=run)["contacts"]
            phases[tick]=[row["phase"] for row in contacts if row["sensor"]
                          and {row["a"],row["b"]}=={"crossing","rotor"}]
            assert phases[tick]==(["begin"] if tick==6 else ["end"]),contacts
        if tick==12:
            aligned=max(drift(name,pair) for name in ["left","right"])
            loose=max(drift(name,control) for name in ["leftBox","rightBox"])
            assert aligned<1e-5 and loose>.1,(aligned,loose)
    advanced=drift("right",pair)
    assert advanced>1 and drift("left",pair)<1e-5
    p.call("run.restore",run=run,snapshot=snap,expectedTick=ticks[-1],requestKey="restore")
    assert step(2,ticks[-1],"restored")==marks[ticks[-1]]
    result=dict(revision=revision,guest=guest,host=hashlib.sha256(p.binary.read_bytes()).hexdigest(),
                releaseDriftMeters=dict(tick=12,prisms=aligned,enclosingBoxes=loose),
                displacementAfterImpulse=advanced,centroid=info["centroid"],volume=info["volume"],
                observed=observed,angularSensor=phases,marks=marks,restored=True)
    return portable_replay(p, browser, run, result)


def portable_replay(p,browser,run,result):
    # A sealed SDK's engine entry point is a small launcher. Distinguish
    # its bytes from the runtime it selects when retaining the receipt.
    runtime=p.binary.parent/("bin/pe" if (p.binary.parent/"bin/pe").is_file() else "bin/outer-engine")
    if runtime.is_file() and (p.binary.parent/"sdk.json").is_file():
        result["sdk"]=dict(name=p.binary.parent.name,hostField="launcher",
                           executable=hashlib.sha256(runtime.read_bytes()).hexdigest())
    if p.client:
        marks=result["marks"]
        p.export(result["revision"])
        route=p.temp/"play.json"
        route.write_text(json.dumps(p.call("run.recording",run=run)["recording"]))
        result.update(build=p.build,player=hashlib.sha256((p.base/"player_bg.wasm").read_bytes()).hexdigest(),
                      wasm=json.loads(p.node("navigation_sdk.mjs",p.base,route,json.dumps(marks))))
        if browser:
            result["browser"]=json.loads(p.node("mass-browser.mjs",p.base,route,json.dumps(marks)))
    return result


if __name__=="__main__":
    with fixture("solid") as (project,browser):
        print(json.dumps(verify(project,browser),indent=2))

