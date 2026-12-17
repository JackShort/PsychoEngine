"""Black-box slot, fallback, read barrier, physics, export and browser checks.

Run python3 -B tests/provider-slots.py target/provider-proof --browser.
The fixture is a constant query and a corner marker. The same two buoys,
gameplay source and scene are used throughout the visual comparison.
"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/provider-slots"
TICKS = 180
PROBES = [[1.5, .5, -1], [-1.5, -.5, -1], [1.5, 2, -1], [1.5, -3, -1]]
PROVIDER = "sample"
SURFACE, DRAW = "water.surface", "water.render"


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def write(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def fields(**declarations):
    return {name: {"type":type_name} for name, type_name in declarations.items()}


def guest(surface=False, render=False, outside="builtin", name=PROVIDER, draw=True):
    method = dict(mode="query", params=fields(point="vec3"),
                  results=fields(height="f32",normal="vec3",velocity="vec3",foam="f32",wet="bool"))
    sim = dict(stateBytes=4, methods={"surface":method})
    slots, grants = {}, ["method.read","method.write"]
    if surface:
        slots[SURFACE] = dict(version=1,method="surface",outside=outside)
    if render:
        slots[DRAW] = {"version":1,"pass":"surfaceDraw"}
    if slots:
        sim["providers"] = slots
        grants.extend(slots)
    manifest = dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
                    simulation=sim,imports=["psy_v2.param","psy_v2.result"],capabilities=grants,
                    limits=dict(fuel=10000,memoryPages=1,hostCalls=8,outputs=6))
    if draw:
        grants.extend(["gpu.frame","gpu.render"])
        marker = dict(id="surfaceDraw",stage="draw",vertices=3,depth="none",
                      source=FIXTURE.with_suffix(".wgsl").read_text())
        manifest["gpu"] = dict(abi=1,budget=dict(bytes=512,invocations=0,vertices=3),passes=[marker])
    return dict(id=name,wat=FIXTURE.with_suffix(".wat").read_text(),manifest=manifest,grants=sorted(grants))


class Project:
    def __init__(self, engine, root, preview):
        self.root = root
        self.engine = engine.resolve()
        self.preview = preview
        self.env = {k:v for k,v in os.environ.items() if k!="ENGINE_SOCKET"}
        self.env["ENGINE_STATE"] = str(root/"state")
        self.session = None
        self.n = 0
        self.rejections = {}
        self.write("project.create", template="blank", path=str(root/"game"))
        opened = self.write("session.open",project=str(root/"game"),branch="main",
                             capabilities=["read","stage","commit","execute","acquire"])
        self.session = opened["session"]
        self.base = opened["revision"]

    def __call__(self, op, refusal=None, **args):
        if self.session:
            args["session"] = self.session
        p = subprocess.run([self.engine,op,"--args","-"],text=True,capture_output=True,cwd=ROOT,
                           env=self.env,input=json.dumps(args),timeout=150)
        if refusal is None:
            assert p.returncode==0,(op,p.stdout[:1600],p.stderr[:400])
            return json.loads(p.stdout)
        assert p.returncode!=0 and p.stdout,(op,refusal,p.stdout[:800],p.stderr[:400])
        data = json.loads(p.stdout)
        assert data.get("ok") is False, data
        self.rejections[refusal] = {k:data[k] for k in ("code","message") if k in data}
        return data

    def write(self, op, **args):
        self.n += 1
        return self(op,requestKey=f"slot-{self.n}",**args)

    def head(self):
        return self("session.attach")["revision"]

    def install(self, item):
        return self.write("plugin.install",base=self.head(),**item)["revision"]

    def remove(self, name=PROVIDER):
        return self.write("plugin.remove",base=self.head(),id=name)["revision"]

    def export(self, revision, label):
        self.write("workspace.sync",base=revision)
        path = self.root / "game/dist" / label
        session, self.session = self.session, None
        try:
            export = self("export",project=str(self.root/"game"),output="dist/"+label)
            receipt = self("verify",path=str(path))
        finally:
            self.session = session
        build = export["build"]
        assert receipt["build"]==build and receipt["verified"]>8
        folder = next(path.rglob("world.json")).parent
        world = json.loads((folder/"world.json").read_text())
        world["game"]["play"].pop("plugins",None)
        scene_hash = sha256(json.dumps(world,sort_keys=True).encode()).hexdigest()
        return dict(build=build,client=folder.relative_to(path).as_posix(),baseSceneSha256=scene_hash,
                    gameplaySha256=digest(self.root/"game/scripts/game.psy"),
                    playerSha256=digest(folder/"player_bg.wasm"),
                    codeSha256=digest(folder/"orders.psbc"),worldSha256=digest(folder/"world.json"))

    def mcp_water(self, run):
        msgs = [{"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-11-25","capabilities":{},
                "clientInfo":{"name":"provider-check","version":"1"}}},
                {"jsonrpc":"2.0","method":"notifications/initialized","params":{}},
                {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"water_query",
                  "arguments":{"session":self.session,"run":run,"points":PROBES}}}]
        inp = "".join(json.dumps(row)+"\n" for row in msgs)
        p = subprocess.run([self.engine,"mcp","--tools","water"],text=True,capture_output=True,cwd=ROOT,
                           env=self.env,input=inp,timeout=60,check=True)
        return next(row["result"]["structuredContent"] for row in map(json.loads,p.stdout.splitlines())
                    if row.get("id")==2)


def scene(p):
    terrain=dict(form="flat",elevation=-2,water="sea",waterColor="#175477",
                 hydrology={"bodies":[dict(id="base",kind="ocean",height=0,drag=6)]})
    ops = [dict(op="terrain.configure",value=terrain),
           dict(op="game.set",field="environment.waterY",value=0),
           dict(op="script.set",id="game",source=FIXTURE.with_suffix(".psy").read_text()),
           dict(op="set",entity="camera",component="Transform",field="translation",value=[0,6,7]),
           dict(op="set",entity="camera",component="Camera",field="target",value=[0,0,0])]
    for name,x,color in (("east",3,"#FCBD37"),("west",-3,"#FA6250")):
        body=dict(kind="dynamic",shape=dict(type="sphere",radius=.3),buoyancy=2,canSleep=False)
        visual=dict(kind="sphere",size=[.6,.6,.6],color=color,segments=24)
        ops.append(dict(op="create",id=name,at=[x,3.55,0],components=dict(Body=body,Visual=visual)))
    return p.write("scene.patch",base=p.base,ops=ops)["revision"]


def claims(*installed):
    expected={key:dict(item,owner=slot["id"]) for slot in installed
              for key,item in slot["manifest"]["simulation"].get("providers",{}).items()}
    if SURFACE in expected:
        expected[SURFACE].setdefault("outside","builtin")
    return expected


def expect_levels(providers):
    surface = providers.get(SURFACE)
    return [1.25 if surface else 0, None if surface and surface["outside"]=="dry" else 0]


def check_water(result, providers, preview, tick):
    assert result["tick"]==tick and result["configured"], result
    if not preview:
        assert result["providers"]==providers, (result,providers)
        cost = result["providerCost"]
        if SURFACE in providers:
            # Three valid probes. The last one is below the bed and is culled.
            assert cost["queries"]==3 and cost["hostCalls"]==18 and cost["fuel"]>0,cost
            assert cost["copyBytes"]==3*(65536+4),cost
        else:
            assert cost==dict(queries=0,hostCalls=0,fuel=0,copyBytes=0),cost
    east, west, upper, below = result["samples"]
    e,w = expect_levels(providers)
    assert east["height"]==upper["height"]==e and below is None, result
    assert east["waterDepth"]==e+2 and east["depth"]==max(0,e-.5), result
    assert east["normal"]==[0,1,0] and east["velocity"]==[0,0,0], result
    assert east["submerged"]==(e>0) and not upper["submerged"]
    if tick==0:
        assert east["foam"]==(.25 if e else 0)
    if e:
        assert east["id"]==providers[SURFACE]["owner"], east
    if w is None:
        assert west is None
    else:
        assert west["id"]=="base" and west["height"]==w and west["depth"]==.5


def positions(p, run):
    return {row["id"]:row["translation"] for row in p("play.actors",run=run)["rows"]}


def sample(p, label, rev, *items):
    expected = claims(*items)
    meta = p("plugin.inspect",revision=rev)
    assert {m["id"] for m in meta["plugins"]}=={m["id"] for m in items}
    if not p.preview:
        assert meta["providers"]==expected, meta
        catalog=meta["host"]["simulation"]["providers"]
        assert catalog[SURFACE]["default"]=="builtin" and catalog[DRAW]["stage"]=="draw"
        assert p("water.inspect",revision=rev)["providers"]==expected
        authored=p("water.sample",revision=rev,points=PROBES)
        assert authored["poses"]=="authored" and authored["samples"][0]["height"]==0
    begin = p.write("run.start",revision=rev,seat=0)
    run = begin["run"]
    def water():
        return p("water.query",run=run,points=PROBES)
    first = water()
    check_water(first,expected,p.preview,0)
    assert water()==first and p("run.inspect",run=run)["digest"]==begin["digest"]
    first_step = p.write("run.step",run=run,expectedTick=0,ticks=1)
    assert first_step["tick"]==1,first_step
    at_one = p("play.inspect",run=run)["state"]
    levels = expect_levels(expected)
    assert at_one=={"tick":1,"immediate":levels}, at_one
    halfway = p.write("run.step",run=run,expectedTick=1,ticks=89)
    assert halfway["tick"]==90,halfway.get("failure")
    snap = p.write("run.snapshot",run=run,expectedTick=90)["snapshot"]
    def finish():
        result = p.write("run.step",run=run,expectedTick=90,ticks=TICKS-90)
        assert result["tick"]==TICKS,result.get("failure")
        return result["digest"]
    final = finish()
    game = p("play.inspect",run=run)
    state = game["state"]
    assert state==dict(tick=TICKS,immediate=levels,direct=levels,delayed=levels),state
    end = water()
    check_water(end,expected,p.preview,TICKS)
    pos = positions(p,run)
    assert abs(pos["east"][1]-levels[0])<.19,(label,levels,pos)
    if levels[1] is None:
        assert pos["west"][1]<-1.5, pos
    else:
        assert abs(pos["west"][1])<.1, pos
    if label in ("baseline","combined"):
        assert p.mcp_water(run)==end
        via_script = p.write("script.run",input=dict(run=run,points=PROBES),
                             source='return await call("water.query",ctx.input)')["result"]
        assert via_script==end
    assert p("run.inspect",run=run)["digest"]==final
    p.write("run.restore",run=run,expectedTick=TICKS,snapshot=snap)
    assert finish()==final and water()==end and positions(p,run)==pos
    return dict(revision=rev,providers=expected,digest=final,tick=TICKS,state=state,poses=pos,
                first=first["samples"],last=end["samples"],tick1=at_one,checkpoint=halfway["digest"],
                restored=True,initialDigest=begin["digest"],queryCost=first.get("providerCost"))


def method_check(p):
    calls = [dict(tick=1,method="surface",args=dict(point=v)) for v in PROBES[:3]]
    result = p("plugin.run",id=PROVIDER,case=dict(calls=calls))
    methods = result["report"]["methods"]
    for index,row in enumerate(methods):
        assert row["result"]==dict(height=1.25,wet=index!=1,normal=[0,1,0],velocity=[0,0,0],foam=.25)
    p("plugin.run",id=PROVIDER,case=dict(calls=[dict(tick=1,method="surface",args=dict(point=[9,0,0]))]),
      refusal="explicitGuestTrap")
    assert "unreachable" in p.rejections["explicitGuestTrap"]["message"]
    return methods


def read_only_boundary(p):
    # A query may edit its private scratch area but cannot publish a channel.
    source = guest(draw=False)
    spec = source["manifest"]
    spec["simulation"]["methods"]["surface"].pop("mode")
    spec["simulation"]["channels"] = {"proof":{"maxBytes":4}}
    spec["imports"].append("psy_v2.publish")
    spec["capabilities"].append("channel.write")
    source["grants"].append("channel.write")
    head = '(memory (export "memory") 1)'
    function = '(import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32) (result i32)))'
    source["wat"] = source["wat"].replace(head,function + "\n  " + head).replace(
        ";; point at", "i32.const 2363230601 i32.const 16 i32.const 4 i32.const 0 i32.const 0 call $publish drop\n    ;; point at")
    p.install(source)
    case = {"calls":[dict(tick=1,method="surface",args=dict(point=PROBES[0]))]}
    error = p("plugin.run",id=PROVIDER,case=case,refusal="defaultQueryWrite")
    assert "read-only" in error["message"], error
    p.remove()


def rejection_checks(p):
    base = p.head()
    before = p("plugin.inspect")
    def refuse(label, item):
        error = p.write("plugin.install",base=base,**item,refusal=label)
        assert p.head()==base and p("plugin.inspect")==before
        assert error["code"] not in ("revision_conflict","request_key_mismatch","capability_denied")
        return error

    for slot in (SURFACE,DRAW):
        item = guest(True,True)
        item["grants"].remove(slot)
        refuse("denied."+slot,item)
        item["manifest"]["capabilities"].remove(slot)
        refuse("undeclared."+slot,item)
        item = guest(True,True)
        item["manifest"]["simulation"]["providers"][slot]["version"] = 9
        refuse("version."+slot,item)
    for kind in ("missing","command","input","result","outside","unknownSlot","wrongPass","stage"):
        item = guest(True,True)
        spec = item["manifest"]["simulation"]
        slots = spec["providers"]
        method = spec["methods"]["surface"]
        if kind=="missing":
            slots[SURFACE]["method"] = "absent"
        elif kind=="command":
            method["mode"] = "command"
        elif kind=="input":
            method["params"]["point"] = {"type":"vec2"}
        elif kind=="result":
            del method["results"]["normal"]
        elif kind=="outside":
            slots[SURFACE]["outside"] = "invalid"
        elif kind=="unknownSlot":
            slots["unsupported"] = slots.pop(SURFACE)
        elif kind=="wrongPass":
            slots[DRAW]["pass"] = "absent"
        else:
            post = item["manifest"]["gpu"]["passes"][0]
            post["stage"] = "post"
            post["source"] = post["source"].split("@fragment")[0]+"""
@fragment fn fs_main()->@location(0) vec4f { return vec4f(1.); }
"""
        refuse(kind,item)
    for slot in (SURFACE,DRAW):
        other = guest(slot==SURFACE,slot==DRAW,name="other",draw=slot==DRAW)
        problem = refuse("conflict."+slot,other)
        assert slot in json.dumps(problem),problem


def trap_checks(p, export):
    original = p.head()
    run = p.write("run.start",revision=original,seat=0)["run"]
    before = p("run.inspect",run=run)
    failed = p("water.query",run=run,points=PROBES[:1]+[[9,0,0]],refusal="queryTrap")
    assert "unreachable" in json.dumps(failed),failed
    assert p("run.inspect",run=run)==before
    assert p("water.query",run=run,points=PROBES)["samples"][0]["height"]==1.25
    script = FIXTURE.with_suffix(".psy").read_text().replace(
        "const east =", 'if (f.tick === 4) f.scene({type:"water",point:[9,0,0]})\n  const east =')
    fault = p.write("scene.patch",base=original,ops=[dict(op="script.set",id="game",source=script)])["revision"]
    run = p.write("run.start",revision=fault,seat=0)["run"]
    before = p.write("run.step",run=run,expectedTick=0,ticks=3)
    stable = positions(p,run)
    after = p.write("run.step",run=run,expectedTick=3,ticks=5)
    assert after["tick"]==3 and after["digest"]==before["digest"],after
    assert after["failure"]["lastValidTick"]==3 and "unreachable" in after["failure"]["message"]
    assert positions(p,run)==stable
    record=dict(revision=fault,tick=3,digest=after["digest"],error=after["failure"]["message"][:450])
    if export:
        record["export"]=p.export(fault,"sensorTrap")
    p.write("revision.revert",revision=fault,base=fault)
    return record


def render_only(name=PROVIDER):
    item = guest(render=True,name=name)
    manifest = item["manifest"]
    del item["wat"]
    manifest["simulation"] = {"providers":manifest["simulation"]["providers"]}
    manifest["imports"] = []
    manifest["limits"] = dict(fuel=0,memoryPages=0,hostCalls=0,outputs=0)
    item["grants"] = manifest["capabilities"] = [DRAW,"gpu.frame","gpu.render"]
    return item


def output_boundary(p):
    # Moving outside still requires all five outputs. Invalid wet values fail
    # without committing any caller-owned simulation or body state.
    mutations = {
        "missingOutside":(lambda src:"\n".join(line for line in src.splitlines()
                                  if "i32.const 1077441436 " not in line),PROBES[1],"must write"),
        "downwardNormal":(lambda src:src.replace("24) (f32.const 1)","24) (f32.const -1)"),
                          PROBES[0],"normal"),
        "badFoam":(lambda src:src.replace("44) (f32.const 0.25)","44) (f32.const 1.5)"),
                   PROBES[0],"foam"),
    }
    for label,(change,point,reason) in mutations.items():
        item=guest(surface=True,draw=False)
        item["wat"]=change(item["wat"])
        rev=p.install(item)
        run=p.write("run.start",revision=rev,seat=0)["run"]
        before=p("run.inspect",run=run)
        failed=p("water.query",run=run,points=[point],refusal=label)
        assert reason in json.dumps(failed),failed
        assert p("run.inspect",run=run)==before
    bounded=guest(surface=True,draw=False)
    bounded["manifest"]["limits"]["memoryPages"]=64
    rev=p.install(bounded)
    run=p.write("run.start",revision=rev,seat=0)["run"]
    before=p("run.inspect",run=run)
    info=p("water.query",run=run,points=PROBES[:1])
    assert info["providerCost"]["copyBytes"]==64*65536+4
    err=p("water.query",run=run,points=PROBES[:1]*64,refusal="aggregateBudget")
    assert "budget" in json.dumps(err) and p("run.inspect",run=run)==before
    p.remove()


def physics_fault(p):
    item = guest(surface=True,draw=False)
    # Only the body centroid is at x=3. Script probes use x=1.5.
    item["wat"] = item["wat"].replace("(f32.const 9)", "(f32.const 3)")
    rev = p.install(item)
    run = p.write("run.start",revision=rev,seat=0)
    location = positions(p,run["run"])
    after = p.write("run.step",run=run["run"],expectedTick=0,ticks=1)
    assert after["tick"]==0 and after["digest"]==run["digest"], after
    assert "unreachable" in after["failure"]["message"]
    assert positions(p,run["run"])==location
    p.write("revision.revert",base=rev,revision=rev)
    return dict(revision=rev,tick=after["tick"],digest=after["digest"],
                error=after["failure"]["message"][:450])


def package_check(p):
    """The same fixture also ships as a disposable, self-contained local release."""
    start=p.head()
    folder=p.root/"guest"
    source=guest(surface=True,render=True)
    p.write("plugin.package.create",id=PROVIDER,template="simulation-v2",path=str(folder))
    package=json.loads((folder/"plugin.json").read_text())
    package.update(title="Slot diagnostic",description="Read constant values and draw a screen-space marker.",
                   capabilities=["diagnostic.slots"],permissions=source["grants"],
                   resources=source["manifest"]["limits"])
    package["wasm"]["manifest"]=source["manifest"]
    write(folder/"plugin.json",package)
    (folder/package["wasm"]["entry"]).write_text(source["wat"])
    (folder/package["docs"]).write_text("Test the public slot contract. No game logic.\n")
    (folder/package["examples"][0]).write_text(
        "return await call('plugin.run',{id:'sample',case:{calls:[{tick:1,method:'surface',args:{point:[1,0,0]}}]}})")
    write(folder/package["tests"][0],[dict(name="sample",case={"calls":[
        dict(tick=1,method="surface",args=dict(point=PROBES[0]))]},
        expect=dict(methods=[dict(result=dict(height=1.25,wet=True))]))])
    allow={PROVIDER:source["grants"]}
    published=p.write("plugin.package.publish",path=str(folder),output=str(p.root/"local"),
                      allow=allow,examples=True)
    assert not published["uploaded"] and published["verification"]["examples"]["passed"]==1
    release=published["release"]
    p.write("registry.add",id="temporary",source=str(p.root/"local"),sha256=published["indexSha256"])
    options=dict(id=PROVIDER,base=start,registry="temporary",sha256=release["sha256"])
    review=p("plugin.package.install",dryRun=True,**options)["details"]
    assert review["required"]==allow and not review["executed"]
    p.write("plugin.package.install",refusal="packageGrants",**options)
    assert p.head()==start
    installed=p.write("plugin.package.install",allow=allow,**options)
    check=sample(p,"packaged",installed["revision"],source)
    p.write("registry.remove",id="temporary",expected=published["indexSha256"])
    rolled=p.write("plugin.package.rollback",base=p.head(),to=start)
    assert p("plugin.inspect")["providers"]=={} and p("plugin.package.list")["count"]==0
    return dict(archiveSha256=release["sha256"],providers=check["providers"],
                state=check["state"],rollbackRevision=rolled["revision"],uploaded=False)


def run_suite(args, temp):
    p=Project(args.engine,temp,args.preview)
    reports={}
    info=dict(launcherSha256=digest(p.engine),
              fixtureSha256={ext:digest(FIXTURE.with_suffix("."+ext)) for ext in ("psy","wat","wgsl")},
              preview=args.preview,scenarios=reports)
    base = scene(p)

    def exercise(label, *items, ship=True):
        rev = p.head()
        print("Testing",label,rev,flush=True)
        case = sample(p,label,rev,*items)
        reports[label] = case
        if ship and not args.native_only:
            result = p.export(rev,label)
            case["export"]=result
            if label!="baseline":
                first = reports["baseline"]["export"]
                for key in ("gameplaySha256","playerSha256","baseSceneSha256"):
                    assert result[key]==first[key], (label,key,first,result)
        return case

    baseline = exercise("baseline")
    assert baseline["revision"]==base
    read_only_boundary(p)
    control = guest()
    p.install(control)
    info["methods"] = method_check(p)
    ordinary = exercise("control",control)
    assert ordinary["state"]==baseline["state"] and ordinary["poses"]==baseline["poses"]
    if not args.preview:
        output_boundary(p)
        separate = render_only()
        p.install(separate)
        render = exercise("render",separate)
        assert render["poses"]==baseline["poses"] and render["state"]==baseline["state"]
        sibling = guest(surface=True,name="second",draw=False)
        sibling["manifest"]["simulation"]["methods"]["surface"].pop("mode")
        sibling["manifest"]["simulation"]["providers"][SURFACE].pop("outside")
        p.install(sibling)
        split = exercise("separateOwners",separate,sibling,ship=False)
        p.remove("second")
        p.remove()
        cpu = guest(surface=True)
        p.install(cpu)
        surface = exercise("surface",cpu)
        assert split["poses"]==surface["poses"]
        dry = guest(surface=True,outside="dry",draw=False)
        p.install(dry)
        exercise("dry",dry)
        active = guest(surface=True,render=True)
        p.install(active)
        both = exercise("combined",active)
        assert both["state"]==surface["state"] and both["poses"]==surface["poses"]
        rejection_checks(p)
        info["sensorTrap"] = trap_checks(p,not args.native_only)
        info["physicsTrap"] = physics_fault(p)
        assert p("plugin.inspect")["providers"]==claims(active)
        removal = p.remove()
        assert p("plugin.inspect")["providers"]=={}
        p.write("revision.revert",base=removal,revision=removal)
        rollback=exercise("rollback",active,ship=False)
        assert rollback["digest"]==both["digest"] and rollback["last"]==both["last"]
    p.remove()
    restored = exercise("restored")
    for key in ("state","first","last","poses","digest"):
        assert baseline[key]==restored[key],key
    if not args.native_only:
        assert baseline["export"]==restored["export"]
    if not args.preview:
        info["package"]=package_check(p)
        assert info["package"]["state"]==reports["combined"]["state"]
    info["refusals"]=p.rejections
    assert info["launcherSha256"]==digest(p.engine)
    return info


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    parser.add_argument("--preview",action="store_true",help="only baseline and unbound guest on pre-provider SDKs")
    mode=parser.add_mutually_exclusive_group()
    mode.add_argument("--native-only",action="store_true")
    mode.add_argument("--browser",action="store_true",help="render Standard and Compact on local WebGPU")
    parser.add_argument("--keep-project","--reuse",dest="reuse",type=Path,
                        help="retain temporary project under a fresh directory for browser iteration")
    args=parser.parse_args()
    out=args.output.resolve()
    out.mkdir(parents=True,exist_ok=True)
    with TemporaryDirectory(prefix="provider-slots-") as temporary:
        scratch=Path(temporary)
        if args.reuse:
            scratch=args.reuse.resolve()
            scratch.mkdir(parents=True,exist_ok=False)
        data=run_suite(args,scratch)
        write(out/"native.json",data)
        if not args.native_only:
            subprocess.run(["node",ROOT/"tests/provider-slots.mjs",scratch/"game/dist",out,
                            *(["--browser"] if args.browser else [])],check=True,cwd=ROOT,timeout=360)
        print("Passed",list(data["scenarios"]),len(data["refusals"]),"expected rejections")
