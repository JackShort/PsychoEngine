"""Verify the two-way private-branch method using new synthetic projects."""
import argparse,base64,hashlib,json,os,sys
from pathlib import Path

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("previous",type=Path)
parser.add_argument("candidate",type=Path)
parser.add_argument("output",type=Path)
parser.add_argument("--auxiliary",action="store_true")
args=parser.parse_args()
run=args.output.resolve()
if run.exists():parser.error("Choose a fresh output directory")
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from project import Project,PLUGIN,key,write,with_libraries,Client
read=lambda p:json.loads(p.read_bytes())
pins={"previous":{"version":"0.10.0","sha256":"d15f395619605b6d44d7adfe9ef37a1da38a08ae87cac44e767d782d93bc8932"},
      "candidate":{"version":"0.11.0","sha256":"16265deef9f356ddd48913ca1c0162e22cc4159998feb4f8bc8ae0e39613fa16"}}
allow={"vfx":read(PLUGIN/"tests/permissions.json")}
engine=Path(os.environ["ENGINE"]).resolve()
reader=Client(engine,run/"review-state")
for kind,pin in pins.items():
    info=reader("plugin.package.inspect",path=str(getattr(args,kind).resolve()))["release"]
    assert (info["version"],info["sha256"])==(pin["version"],pin["sha256"])
    assert set(info["permissions"])==set(allow["vfx"])
auxiliary=args.auxiliary
summary={}

def inspect(c):
    game=c("project.inspect")["game"]
    v=game["play"]["pluginInputs"]["vfx"]
    doc,=c("plugin.documents",id="vfx")["rows"]
    return dict(version=game["packageLock"]["vfx"]["version"],input=v["digest"],
        config=hashlib.sha256(base64.b64decode(v["data"],validate=True)).hexdigest(),
        buffers={k:dict(bytes=len(base64.b64decode(b)),sha256=hashlib.sha256(base64.b64decode(b,validate=True)).hexdigest()) for k,b in v.get("buffers",{}).items()},
        doc=doc["digest"],requirement=game["play"]["extensionRequirements"])

def sample(c,revision,tick=15):
    live=c("run.start",revision=revision,seat=0,seed=17,requestKey=key())
    t=live["tick"]
    try:
        step=c("run.step",run=live["run"],expectedTick=t,ticks=tick,requestKey=key())
        t=step["tick"]
        assert t==tick
        return step["digest"]
    finally:
        c("run.stop",run=live["run"],expectedTick=t,requestKey=key())

for role in ("plain","filtered"):
    p=Project(args.previous,run/role,engine)
    c=p.client
    source=with_libraries(PLUGIN/"tests/decals.psy")
    authored=c("script.run",source=source,input=dict(bare=True,held=True,auxiliary=auxiliary),requestKey=key())["result"]
    p.rev=authored["revision"]
    if role=="filtered":
        effect=authored["effect"]
        effect["emitters"][0]["render"][0]["materialFilter"]=dict(version=1,mode="allow",ids=[2])
        p.bind(p.cook("create",dict(effect=effect)),expected=authored["digest"])
    base=origin=p.rev
    pre=inspect(c)
    products={"looks":800} if auxiliary else {}
    if role=="filtered":products["surfaces"]=576
    assert {k:v["bytes"] for k,v in pre["buffers"].items()}==products
    baseline=sample(c,origin)
    after=sample(c,origin,32)
    report=summary[role]=dict(origin=origin,before=pre,digest=baseline,resumed=after,steps=[])
    main=c.session
    pinned=c("run.start",revision=origin,seat=0,seed=17,requestKey=key())["run"]
    active=0
    for op,lock,target in [("update","candidate",dict(path=str(args.candidate.resolve()),id="vfx",sha256=pins["candidate"]["sha256"])),
                           ("rollback","previous",dict(to=origin))]:
        # This demo writes only to a newly-created private project session until acceptance.
        assert c("session.attach")["revision"]==base
        c.session=None
        branch=c("session.open",project=str(p.path),revision=base,capabilities=["read","stage","commit","execute","acquire"],requestKey=key())
        assert branch["revision"]==base and branch["branch"]!="main"
        c.session=branch["session"]
        def require(revision,enabled):
            rules=pre["requirement"]
            value={**rules,"vfx":{**rules["vfx"],"input":enabled}}
            return c("scene.patch",base=revision,ops=[dict(op="game.set",field="play.extensionRequirements",value=value)],
                     requestKey=key())["revision"]
        revision=require(base,False)
        cleared=c("plugin.apply",base=revision,id="vfx",clear=True,requestKey=key())["revision"]
        request=dict(base=cleared,allow=allow,**target)
        c("plugin.package."+op,**request,dryRun=True)
        version=c("plugin.package."+op,**request,requestKey=key())["revision"]
        p.rev=version
        p.release=pins[lock]["sha256"]
        p.bind(p.cook("create",{},files=[dict(id="source",document="receivers")]),expected=pre["doc"])
        valid=require(p.rev,True)
        assert c("plugin.package.test",id="vfx",examples=True)["ok"]
        stage=inspect(c)
        assert stage==dict(pre,version=pins[lock]["version"])
        trial=sample(c,valid)
        assert trial==baseline
        c.session=main
        assert c("session.attach")["revision"]==base
        old=inspect(c)
        assert old["version"]!=stage["version"] and old["requirement"]==pre["requirement"]
        merged=c("branch.merge",base=base,revision=valid,requestKey=key())["revision"]
        promoted=sample(c,merged)
        assert inspect(c)==stage and promoted==baseline
        target=15 if not active else 32
        pinned_state=c("run.step",run=pinned,expectedTick=active,ticks=target-active,requestKey=key())
        active=pinned_state["tick"]
        assert active==target and pinned_state["digest"]==(baseline if target==15 else after)
        base=merged
        report["steps"].append(dict(op=op,private=valid,merged=merged,after=stage,privateTick15=trial,mergedTick15=promoted,pinnedTick=active,pinned=pinned_state["digest"]))
        write(run/"result.json",summary)
        print(role,op,stage["version"],baseline[:14],flush=True)
    c("run.stop",run=pinned,expectedTick=active,requestKey=key())
    assert inspect(c)==pre
