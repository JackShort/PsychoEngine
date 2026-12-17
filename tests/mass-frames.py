"""Full body inertia through PS, both ABI layouts and the exported player."""
import base64
import hashlib
import json
import math
import subprocess

from engine_fixture import fixture, sample


def install(p):
    host = p.mcp("plugin.inspect", sdk="rust")["host"]["simulation"]
    assert host["massProperties"]["bytes"] == 32
    assert host["massFrame"]["bytes"] == 48
    assert host["massFrame"]["read"] == "psy_v2.mass_frame"
    assert host["massFrame"]["write"] == "psy_v2.set_mass_frame"
    (p.temp / "sdk").mkdir()
    for name in ("mod.rs", "types.rs"):
        (p.temp / "sdk" / name).write_text(host["files"][name])
    (p.temp / "basis.rs").write_text(sample("mass-frames", "rust"))
    subprocess.run(
        ["rustc", "--edition", "2024", "--target", "wasm32-unknown-unknown",
         "--crate-type=cdylib", "-C", "opt-level=s", "-C", "link-arg=-zstack-size=65536",
         "-C", "panic=abort", "-C", "strip=symbols", "basis.rs", "-o", "basis.wasm"],
        cwd=p.temp, check=True)
    grants = ["body.mass", "body.read", "method.write", "time.tick"]
    sim = dict(systems=["prePhysics"], systemFuel={"prePhysics":24000},
               methods=dict(measure=dict(fuel=16000,results={
                   name:dict(type=kind) for name,kind in [
                       ("moments","vec3"),("axes","quat"),("legacy","vec3")]})),
               components=dict(Inertial=dict(fields={})))
    imports = ["mass_frame","set_mass_frame","mass","result","frame"]
    manifest = dict(version="1.0.0", abi=2, profile="simulation-v2", targets=["headless","web"],
                    limits=dict(memoryPages=4, fuel=2500000, hostCalls=16, outputs=4),
                    capabilities=grants, imports=["psy_v2."+x for x in imports], simulation=sim)
    guest = (p.temp / "basis.wasm").read_bytes()
    args = dict(id="basis", manifest=manifest, wasm=base64.b64encode(guest).decode(),
                base=p.call("session.attach")["revision"])
    p.call("plugin.install", **args, grants=grants[1:], dryRun=True,
           reject="capability denied: body.mass")
    rev = p.call("plugin.install", **args, grants=grants, requestKey="grant")["revision"]
    return rev, hashlib.sha256(guest).hexdigest()


def author(p, rev):
    body = dict(kind="dynamic", terrain=False, mass=1000, gravityScale=0,
                shape=dict(type="box",halfExtents=[1,0.6,0.9]),
                inertia=[650,700,800],inertiaOrientation=[0.5,0,0,math.sqrt(0.75)],
                velocity=[0.1,0.2,-0.1], angularVelocity=[0.3,0.7,-0.6])
    case = dict(ticks=8,entities=[dict(id="load",at=[0,5,0],body=body,components={"Inertial":{}})],
                calls=[dict(tick=t,method="measure") for t in (1,4,5)])
    report = p.call("plugin.run", id="basis", case=case)["report"]
    first, prior, changed = [row["result"] for row in report["methods"]]
    assert first == prior
    assert first["moments"] == [650,700,800] and first["legacy"] == [650,775,725], first
    assert changed["moments"] == [300,500,580] and changed["legacy"] == [400,400,580], changed
    assert abs(changed["axes"][2]-math.sin(math.pi/8)) < 1e-6
    assert report["entities"]["load"]["massProperties"]["inertiaOrientation"] == changed["axes"]
    fields = ["mass","inertia","inertiaOrientation","worldCenterOfMass"]
    ops = [dict(op="terrain.configure",value=dict(form="void",water="dry")),
           dict(op="game.set",field="play.sdk",value=dict(version=1,actorView=dict(fields=fields))),
           dict(op="script.set",id="game",source=sample("mass-frames","js")),
           dict(op="create",id="load",at=[0,5,0],components=dict(
               Driver={},Body=body,Visual=dict(kind="box",size=[2,1.2,1.8]),
               Extensions={"basis":{"Inertial":{}}}))]
    scene = p.call("scene.patch",ops=ops,base=rev,requestKey="scene")["revision"]
    return scene, changed


def add(a,b):
    return [x+y for x,y in zip(a,b)]


def scale(v,k):
    return [k*x for x in v]


def cross(a,b):
    return [a[i]*b[j]-a[j]*b[i] for i,j in ((1,2),(2,0),(0,1))]


def rotate(q,v):
    # Direct vector rotation without borrowing any solver or engine math.
    n = math.sqrt(sum(x*x for x in q))
    q = scale(q,1/n)
    t = scale(cross(q,v),2)
    return add(add(v,scale(t,q[3])),cross(q,t))


def momentum(row):
    linear = scale(row["velocity"],row["mass"])
    angular = cross(row["worldCenterOfMass"],linear)
    for i,k in enumerate(row["inertia"]):
        axis = [int(a == i) for a in range(3)]
        v = rotate(row["rotation"],rotate(row["inertiaOrientation"],axis))
        w = sum(x*y for x,y in zip(row["angularVelocity"],v))
        angular = add(angular,scale(v,k*w))
    return linear, angular


def proof(p,browser=False):
    base, guest = install(p)
    rev, query = author(p,base)
    run = p.call("run.start", revision=rev, requestKey="start")["run"]
    marks = {}
    bodies = {}
    def advance(start,end,tag):
        step=p.call("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=tag)
        assert step["tick"]==end and not step.get("error"),step
        return step["digest"]

    at = 0
    for tick in (1,3,4,5,12,64):
        marks[tick] = advance(at,tick,"step"+str(tick))
        at = tick
        bodies[tick] = p.mcp("play.actors",run=run,id="load",fields=[
            "mass","rotation","velocity","angularVelocity","inertia","inertiaOrientation",
            "centerOfMass","worldCenterOfMass","autoInertia"])["rows"][0]
        if tick == 3:
            snap=p.call("run.snapshot",run=run,expectedTick=tick,requestKey="snap")["snapshot"]
    assert bodies[1]["mass"]==1000 and bodies[1]["inertia"]==[400,500,650]
    assert abs(bodies[1]["inertiaOrientation"][1]-math.sin(math.pi/12)) < 1e-6
    assert bodies[4]["inertia"]==query["moments"]
    assert bodies[4]["inertiaOrientation"]==query["axes"]
    assert bodies[4]["mass"]==800 and not bodies[4]["autoInertia"]
    state=p.call("play.inspect",run=run)["state"]
    assert state["moments"]==query["moments"]
    assert math.dist(state["axes"],query["axes"])<1e-6
    assert state["readMass"]==800
    P,L=momentum(bodies[3])
    errors={}
    for tick in (4,64):
        p1,l1=momentum(bodies[tick])
        errors[tick]=dict(linear=math.dist(P,p1),angular=math.dist(L,l1))
        assert errors[tick]["linear"]<.003 and errors[tick]["angular"]<.03,errors
    p.call("run.restore",run=run,snapshot=snap,expectedTick=64,requestKey="restore")
    assert advance(3,64,"restored")==marks[64]
    result=dict(revision=rev,guest=guest,digest=marks[64],errors=errors,observed=query,
                deniedWriteWithoutGrant=True,nativeRestore=True,
                host=hashlib.sha256(p.binary.read_bytes()).hexdigest())
    if p.client:
        p.export(rev)
        route = p.temp/"run.json"
        ledger=p.call("run.recording",run=run)["recording"]
        route.write_text(json.dumps(ledger))
        replay=json.loads(p.node("navigation_sdk.mjs",p.base,route,json.dumps(marks)))
        assert replay["digest"]==marks[64]
        result.update(build=p.build,wasm=replay,
                      player=hashlib.sha256((p.base/"player_bg.wasm").read_bytes()).hexdigest())
        if browser:
            result["browser"]=json.loads(p.node("mass-browser.mjs",p.base,route,json.dumps(marks)))
    return result


if __name__=="__main__":
    with fixture("mass-frames") as (project,browser):
        print(json.dumps(proof(project,browser),indent=2))
