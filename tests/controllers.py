"""Public guest-controller proof. Use a fresh folder for each invocation.
python3 -B tests/controllers.py target/controllers --browser
"""
import argparse
import base64
import json
from pathlib import Path
import struct
import subprocess
from gpu_fixture import Client, root, record, build, key, digest

PERMS={"frame":"time.tick","members":"components.read","move":"controller.write",
       "movement":"controller.read","navigation":"navigation.read",
       "publish":"channel.write","channel":"channel.read","result":"method.write"}
BODY=dict(kind="kinematic",shape=dict(type="capsule",radius=.2,halfHeight=.3))
SCRIPT="""return {step(f){
  const last=f.extension("probe").methods.last({}).rows
  if(last[0]!==f.tick-1)throw new Error("controller hook ordering")
  const actors={e001:{rotation:[0,0,0,1]}}
  if(f.tick===4 || f.tick===9){
    actors.gate={actions:[{type:"teleport",value:{
      translation:[0,.55,f.tick===4?2.75:.25],rotation:[0,0,0,1]
    }}]}
  }
  return {actors,state:{last,current:f.actors.e000.movement||null}}
}}"""


def token(text):
    n=2166136261
    for c in text.encode():
        n=((n^c)*16777619)&0xffffffff
    return n


def number(x):
    return struct.unpack("<f",struct.pack("<I",x))[0]


def compile_guest(c,folder):
    host=c("plugin.inspect",sdk="rust")["host"]["simulation"]
    meta=host["controllers"]
    assert meta["page"]==64 and meta["maxMovesPerStage"]==256
    assert meta["navigation"]["page"]>=128
    sdk=folder/"sdk"
    sdk.mkdir()
    for name in ("mod.rs","types.rs"):
        (sdk/name).write_text(host["files"][name])
    header=c("plugin.inspect",sdk="c")["host"]["simulation"]["files"]["psy_v2.h"]
    for name in PERMS:
        assert f"psy_v2_{name}(" in header,name

    (folder/"probe.rs").write_bytes((root/"tests/fixtures/controllers.rs").read_bytes())
    subprocess.run(["rustc","--edition","2024","--target","wasm32-unknown-unknown",
                    "--crate-type=cdylib","-C","opt-level=s","-C","link-arg=-zstack-size=131072",
                    "-C","panic=abort","-C","strip=symbols","probe.rs","-o","probe.wasm"],
                   cwd=folder,check=True)
    raw=base64.b64encode((folder/"probe.wasm").read_bytes()).decode()
    grants=sorted(PERMS.values())
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
        capabilities=grants,imports=["psy_v2."+n for n in PERMS],
        limits=dict(memoryPages=5,fuel=4000000,hostCalls=128,outputs=256),
        simulation=dict(systems=["prePhysics","postPhysics"],
            methods=dict(last=dict(mode="query",fuel=100000,
                results=dict(rows=dict(type="u32",count=44)))),
            components=dict(Walker=dict(fields={})),channels=dict(proof=dict(maxBytes=176))))
    return dict(id="probe",grants=grants,manifest=manifest,wasm=raw),meta


def patch(c,rev,ops):
    return c("scene.patch",base=rev,ops=ops,requestKey=key())["revision"]


def actors():
    for i in range(256):
        at=[12+i%16*2,.5,i//16*2] if i else [-.75,.5,.25]
        yield dict(id=f"e{i:03}",at=at,body=BODY,components=dict(Walker={}))


def author(c,rev):
    gate=dict(op="create",id="gate",at=[0,.55,.25],
              components=dict(Body=dict(kind="kinematic",shape=dict(type="box",halfExtents=[.1,.55,.48]))))

    nav=dict(bounds=[-4,-4,4,4],cell=.5,profiles=dict(walk=dict(radius=.2,height=1),wide=dict(radius=.55)),
             links=[dict(id="crossing",kind="door",body="gate",width=.9,
                         **{"from":[-.75,0,.25]},to=[.75,0,.25],extraCost=.25)])
    ops=[dict(op="game.set",field="play.sdk",value={"version":1}),
         dict(op="terrain.configure",value=dict(form="flat",water="dry")),
         dict(op="script.set",id="game",source=SCRIPT),gate]
    for i,row in enumerate(actors()):
        attrs=dict(Body=row["body"],Extensions=dict(probe=row["components"]))
        if i<2:
            attrs["Driver"]={}
            attrs["Visual"]=dict(kind="box",size=[.35,1,.35])
        ops.append(dict(op="create",id=row["id"],at=row["at"],components=attrs))
    ops.append(dict(op="navigation.configure",value=nav))
    for offset in range(0,len(ops),96):
        rev=patch(c,rev,ops[offset:offset+96])
    return rev


def trial(c,rev):
    run=c("run.start",revision=rev,seat=0,requestKey=key())["run"]
    checks={}
    nav={}
    def advance(start,end):
        row=c("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=key())
        assert row["tick"]==end,str(row)[:1200]
        assert checks.setdefault(end,row["digest"])==row["digest"]
        game=c("play.inspect",run=run)
        channel=game["extensions"]["probe"]["channels"]["proof"]
        assert channel["tick"]==end and channel["used"]==176
        if end<12:
            nav[end]=c("navigation.query",run=run,query=dict(type="inspect",actor="e000",profile="walk"))
        if end>1:
            confirm(game["state"]["last"],nav[end-1],game["state"]["current"])
        return game["state"]["last"]

    results=[]
    for t in range(1,13):
        stats=advance(t-1,t)
        if t>1:
            results.append(stats)
        if t==3:
            snap=c("run.snapshot",run=run,expectedTick=t,requestKey=key())["snapshot"]
    c("run.restore",run=run,snapshot=snap,expectedTick=12,requestKey=key())
    assert advance(3,12)==results[-1]
    c("run.seek",run=run,tick=2,expectedTick=12,requestKey=key())
    assert advance(2,12)==results[-1]
    return results,checks


def session(args):
    folder=args.folder.resolve()
    folder.mkdir(parents=True,exist_ok=True)
    project=folder/"game"
    c=Client(args.engine.resolve(),folder/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",path=str(project),template="blank",requestKey=key())
    opened=c("session.open",project=str(project),branch="main",requestKey=key())
    c.session=opened["session"]
    return folder,project,c,opened["revision"]

def refused(call,needle):
    try:
        call()
    except RuntimeError as exc:
        assert needle in str(exc),str(exc)[:400]
        return needle
    raise AssertionError("expected refusal: "+needle)


def guard(code="move",*,actor="e000",count=1,at=0,payload=None,reserved=0,
          phase=1,outputs=4,who="guard",mode="once",flags=0,pages=1,stride=0):
    imports=[] if code=="none" else ["psy_v2."+code]
    caps=[] if code=="none" else [PERMS[code]]
    use="" if not imports else f'(import "psy_v2" "{code}" (func $op (param i32 i32 i32 i32 i32)(result i32)))'
    if code=="navigation":
        raw=struct.pack("<5I",1,1,0,0,flags)
        params=[at,1024,count,0,reserved]
    elif code=="movement":
        raw=struct.pack("<I",token(actor))
        params=[at,1024,count,4096,16]
    else:
        raw=struct.pack("<II6fII",1,token(actor),.01,-.01,0,.1,.12,42,5,flags)
        params=[at,count,0,0,reserved]
    encoded="".join(f"\\{b:02x}" for b in (payload or raw))
    calls=[]
    for i in range(pages):
        params[0]=at+stride*i
        calls.append(" ".join(f"i32.const {v}" for v in params)+" call $op drop")
    call=" ".join(calls) if imports else ""
    if mode=="duplicate":
        call+=" "+call
    wat=f"""(module
        {use} (memory (export "memory") 1)
        (data (i32.const 0) "{encoded}")
        (func (export "step") (param $phase i32) (result i32)
         local.get $phase i32.const {phase} i32.eq
         if {call} end i32.const 0))"""

    sim=dict(systems=["prePhysics","postPhysics"],components=dict(Walker=dict(fields={})))
    if mode=="readonly":
        sim["methods"]=dict(query=dict(mode="query"))
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                  imports=imports,capabilities=caps,
                  limits=dict(fuel=20000,memoryPages=1,hostCalls=max(pages,5),outputs=outputs),simulation=sim)
    return dict(id=who,grants=caps,manifest=manifest,wat=wat)


def refusals(args):
    folder,project,c,rev=session(argparse.Namespace(engine=args.engine,folder=args.folder/"denied"))
    results={}
    for operation in ("move","movement","navigation"):
        kwargs=guard(operation)
        kwargs["grants"]=[]
        needle="capability denied: "+PERMS[operation]
        results[operation+".denied"]=refused(lambda:c("plugin.install",base=rev,dryRun=True,**kwargs),needle)
    for operation,missing in (("move","prePhysics"),("movement","postPhysics")):
        kwargs=guard(operation)
        kwargs["manifest"]["simulation"]["systems"].remove(missing)
        needle=operation+" requires a "+missing+" hook"
        results[operation+".noHook"]=refused(lambda:c("plugin.install",base=rev,dryRun=True,**kwargs),needle)
    def install(spec):
        nonlocal rev
        rev=c("plugin.install",base=rev,requestKey=key(),**spec)["revision"]
    install(guard("none"))
    install(guard("none",who="peer"))
    def actor(name,x,body=BODY,bound=True):
        attrs=dict(Body=body,Driver={})
        if bound:
            attrs["Extensions"]={owner:dict(Walker={}) for owner in ("guard","peer")}
        return dict(op="create",id=name,at=[x,.5,0],components=attrs)

    def game(expression):
        return dict(op="script.set",id="game",source="return {step(f){return "+expression+"}}")
    rev=patch(c,rev,[dict(op="terrain.configure",value=dict(form="flat",water="dry")),
        dict(op="game.set",field="play.sdk",value={"version":1}),
        game("{}"),actor("e000",0),actor("rear",2,bound=False),
        actor("dynamic",4,BODY|{"kind":"dynamic"}),actor("sensor",6,BODY|{"sensor":True}),
        dict(op="navigation.configure",value=dict(bounds=[-4,-4,4,4],cell=.5,
                                                   profiles=dict(walk=dict(radius=.2,height=1))))])
    def fails(test,match):
        run=c("run.start",revision=rev,requestKey=key())["run"]
        before=c("play.inspect",run=run)
        bad=c("run.step",run=run,expectedTick=0,ticks=1,requestKey=key())
        assert bad["tick"]==0 and bad["failure"]["lastValidTick"]==0,(test,str(bad)[:300])
        after=c("play.inspect",run=run)
        assert before["state"]==after["state"] and before["extensions"]==after["extensions"]
        assert match in bad["failure"]["message"],(test,str(bad)[:600])
        results[test]=bad["failure"]["message"][:240]
        c("run.stop",run=run,expectedTick=0,requestKey=key())
    for label,spec,reason in [
        ("unbound",guard(actor="rear"),"requires an extension binding"),
        ("dynamic",guard(actor="dynamic"),"enabled solid kinematic"),
        ("sensor",guard(actor="sensor"),"enabled solid kinematic"),
        ("unknown",guard(actor="missing"),"unknown entity"),
        ("double",guard(mode="duplicate"),"conflicting controller writes"),
        ("oversize",guard(count=65),"64 rows"),
        ("reserved",guard(reserved=3),"zero reserved"),
        ("pointer",guard(at=65500),"outside linear memory"),
        ("outputs",guard(outputs=0),"output budget"),
        ("flags",guard(flags=64),"known flags"),
        ("late",guard(phase=2),"requires prePhysics"),
        ("early",guard("movement"),"requires postPhysics"),

        ("oversizeResults",guard("movement",phase=2,count=65),"64 rows"),
        ("oversizeNav",guard("navigation",count=129),"capacity 0..128"),
        ("badNavPointer",guard("navigation",at=65528),"outside linear memory"),
        ("badNavFlags",guard("navigation",flags=2),"known flags"),
        ("badNavReserved",guard("navigation",reserved=2),"reserved navigation"),
        ("nonFinite",guard(payload=struct.pack("<II6fII",1,token("e000"),float("nan"),0,0,.2,.08,45,4,0)),
         "finite one-tick move"),
    ]:
        install(spec)
        fails(label,reason)
    install(guard(mode="readonly",phase=token("query")))
    rev=patch(c,rev,[game('{state:f.extension("guard").methods.query({})}')])
    fails("query","move requires prePhysics")
    rev=patch(c,rev,[game("{}")])
    install(guard())
    install(guard(who="peer"))
    fails("dualOwner","conflicting controller writes")
    install(guard("none",who="peer"))
    for label,op in [
        ("scriptIntent",'{actions:[{type:"moveAndSlide",value:{displacement:[0,0,.04]}}]}'),
        ("scriptTarget",'{translation:[0,.5,.1]}'),
        ("scriptVelocity",'{velocity:[.1,0,0]}'),
        ("scriptRoute",'{navigate:{to:[-1,0,1],speed:1}}')
    ]:
        rev=patch(c,rev,[game("{actors:{e000:"+op+"}}")])
        fails(label,"conflicting controller writes")
    rev=patch(c,rev,[game("{}")]+[actor(f"face{i}",10+i*2,bound=False) for i in range(9)])
    def nav(table=2,name="walk",ignore=None,flags=0):
        return struct.pack("<5I",1,table,token(name),token(ignore) if ignore else 0,flags)
    for label,spec,reason in [
        ("noProfile",guard("navigation",payload=nav(name="missing")),"unknown navigation profile"),
        ("badTable",guard("navigation",payload=nav(table=5)),"unknown navigation table"),
        ("badIgnore",guard("navigation",payload=nav(ignore="dynamic")),"enabled solid kinematic"),
        ("ignoreBaked",guard("navigation",payload=nav(ignore="rear",flags=1)),"one live navigation profile"),
        ("viewBudget",guard("navigation",payload=b"".join(nav(ignore=f"face{i}") for i in range(9)),
                            stride=20,pages=9),"8 live views"),
        ("liveBudget",guard("navigation",payload=nav(),count=128,pages=33),"live query budget"),
        ("rowBudget",guard("navigation",payload=nav(table=3,flags=1),count=128,pages=513),"row budget"),
        ("resultBody",guard("movement",phase=2,actor="dynamic"),"solid kinematic body"),
        ("resultAddress",guard("movement",phase=2,at=65534),"outside linear memory"),
    ]:
        install(spec)
        fails(label,reason)

    # Neither guest individually exceeds its output allowance. The stage
    # rejects their 257th request even though it has a distinct owner.
    install(guard())
    people=[]
    raw=bytearray()
    for i in range(256):
        name=f"body{i:03}"
        people.append(dict(op="create",id=name,at=[i%16*2,.5,10+i//16*2],
                           components=dict(Body=BODY,Extensions=dict(peer=dict(Walker={})))))
        raw.extend(struct.pack("<II6fII",1,token(name),.01,-.01,0,.1,.12,42,5,0))
    for i in range(0,256,64):
        rev=patch(c,rev,people[i:i+64])
    install(guard(who="peer",payload=raw,count=64,outputs=256,pages=4,stride=40*64))
    fails("stageLimit","more than 256 controller moves")
    return results


def confirm(stats,nav,current):
    t=stats[0]
    assert stats[1]==stats[2]==256
    assert stats[6]==token("@terrain")
    assert stats[11]==(4 if t%2 else 8) and stats[23]==(64 if t%2 else 32)
    assert stats[12:16]==[2,256,1840,1]
    assert stats[16]==stats[17]==6
    assert stats[18]==stats[19]*2 and bool(stats[19])==(t<4 or t>=9)
    assert stats[20]==token("crossing") and abs(number(stats[21])-.9)<1e-6
    assert stats[22]==1750 and stats[40:42]==[884,2]
    assert stats[43]==(stats[7]|16)
    assert current["grounded"] and current["support"]=="@terrain"
    assert abs(number(stats[8])-current["translation"][0])<2e-5
    assert abs(number(stats[9])-current["displacement"][0])<2e-5
    assert abs(number(stats[10])-current["normal"][1])<2e-5
    assert bool(stats[7]&4)==current["blocked"]==(t in (2,3))
    assert stats[42]==len(current["hits"])
    assert stats[5]==sum(h["id"]=="gate" for h in current["hits"])
    assert stats[4]==510+len(current["hits"])
    assert struct.pack("<8I",*stats[24:32]).hex()==nav["meshRevision"]
    assert struct.pack("<8I",*stats[32:40]).hex()==nav["navigationRevision"],(t,stats,nav)
    assert nav["links"][0]["open"]==bool(not stats[19])
    assert nav["stats"]["accepted"]==stats[13]


def observe(args):
    # A read-only observer may inspect a scripted actor without owning it.
    # A diagnostic freeze restores the old pose, including prior movement.
    # That previous report must never be relabelled with the current tick.
    _,_,c,rev=session(argparse.Namespace(engine=args.engine,folder=args.folder/"observer"))
    grants=["controller.read","components.write"]
    fields=dict(flags=dict(type="u32"),tick=dict(type="u32"),dx=dict(type="f32"),hits=dict(type="u32"))
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
          imports=["psy_v2.movement","psy_v2.set"],capabilities=grants,
          limits=dict(fuel=20000,memoryPages=1,hostCalls=5,outputs=4),
          simulation=dict(systems=["postPhysics"],components=dict(Status=dict(fields=fields))))
    def write(name,offset):
        return f"""i32.const {token("observer")} i32.const {token("Status")}
            i32.const {token(name)} i32.const {1024+offset} i32.const 1 call $set drop"""
    wat=f"""(module
      (import "psy_v2" "movement" (func $get (param i32 i32 i32 i32 i32) (result i32)))
      (import "psy_v2" "set" (func $set (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (func (export "step") (param i32)(result i32)
        i32.const 0 i32.const {token("e000")} i32.store
        i32.const 0 i32.const 1024 i32.const 1 i32.const 4096 i32.const 16 call $get drop
        {write("flags",12)} {write("tick",8)} {write("dx",28)} {write("hits",64)} i32.const 0))"""

    rev=c("plugin.install",id="reader",base=rev,requestKey=key(),manifest=manifest,
          grants=grants,wat=wat)["revision"]
    script="""return {step(f){
      if (f.tick===2) return {}
      return {actors:{e000:{actions:[{type:"moveAndSlide",value:{displacement:[.05,-.01,0]}}]}}}
    }}"""
    rev=patch(c,rev,[dict(op="terrain.configure",value=dict(form="flat",water="dry")),
        dict(op="script.set",id="game",source=script),
        dict(op="create",id="e000",at=[0,.5,0],components=dict(Driver={},Body=BODY)),
        dict(op="create",id="observer",at=[0,3,0],components=dict(Driver={},Extensions=dict(reader=dict(Status={}))))])
    def read(run,tick):
        row=c("run.step",run=run,expectedTick=tick-1,ticks=1,requestKey=key())
        assert row["tick"]==tick,str(row)[:350]
        actor=c("play.actors",run=run,id="observer",fields=["extensions"])["rows"][0]
        got=actor["extensions"]["reader"]["Status"]
        assert got["tick"]==tick,got
        return got
    main=c("run.start",revision=rev,requestKey=key())["run"]
    first=read(main,1)
    fork=c("run.fork",run=main,expectedTick=1,tick=1,experiment=True,requestKey=key())["run"]
    c("run.intervene",run=fork,expectedTick=1,changes=dict(freeze=dict(actors=["e000"])),requestKey=key())
    idle=read(main,2)
    frozen=read(fork,2)
    c("run.intervene",run=fork,expectedTick=2,changes=dict(freeze=dict(actors=[])),requestKey=key())

    resumed=read(fork,3)
    assert first["flags"]==3 and abs(first["dx"]-.05)<1e-5 and first["hits"]>0,first
    assert idle==dict(tick=2,flags=0,hits=0,dx=0),idle
    assert frozen==dict(tick=2,flags=32,hits=0,dx=0),frozen
    assert resumed==read(main,3) and resumed["flags"]==3
    return dict(first=first,idle=idle,frozen=frozen,resumed=resumed)


def verify(args):
    folder,project,c,rev=session(args)
    setup,meta=compile_guest(c,folder)
    rev=c("plugin.install",base=rev,requestKey=key(),**setup)["revision"]
    case=dict(ticks=2,entities=list(actors()))
    report=c("plugin.run",id="probe",case=case)["report"]
    for hook in report["hooks"]:
        assert hook["prePhysics"]["controllerMoves"]==256
        assert hook["postPhysics"]["movementRows"]==257
    rev=author(c,rev)
    stats,checks=trial(c,rev)
    info=dict(engine=digest(args.engine),guest=digest(folder/"probe.wasm"),controllers=meta,
              hooks=report["hooks"],case=report["digest"],revision=rev,packets=stats,digests=checks,
              refusals=refusals(args),observer=observe(args))
    if args.browser or args.build_only:
        info.update(build(c,project,rev,c("plugin.inspect")))
    record(folder/"controller.json",info)
    print(json.dumps(dict(checks=len(checks),packets=len(stats),refusals=len(info["refusals"]),
                         case=report["digest"],build=info.get("build"))))
    if args.browser:
        subprocess.run(["node","tests/controllers.mjs",str(folder)],check=True,cwd=root)


if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("folder",type=Path)
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--browser",action="store_true")
    p.add_argument("--build-only",action="store_true")
    verify(p.parse_args())

