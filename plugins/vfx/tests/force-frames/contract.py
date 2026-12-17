"""Check public discovery, pressure and project upgrades on a pair of local releases."""
import argparse
import hashlib
import json
import sys
from pathlib import Path

here=Path(__file__).resolve().parent
sys.path.insert(0,str(here.parent))
from project import Project,PLUGIN,key,write,artifact_bytes,with_libraries
from authoring import mcp,refusal
from owners import check

def read(path):
    return json.loads(path.read_bytes())

def single(update):
    return dict(schema=1,id="lens",emitters=[
        dict(id="dust",shape=dict(type="point",at=[1,0,0]),capacity=2,
             spawn=dict(bursts=[dict(time=0,count=1)]),init=dict(life=1),
             update=[dict(id="test",**update)],render=[dict(type="sprite")])])

def discovery(args):
    p=Project(args.candidate,args.output/"discovery")
    c=p.client
    detail=p.cook("describe",dict(topic="motion"))["report"]["details"]
    rpc=mcp(p,("motion",))
    ps=c("script.run",source="""const {methods}=await studio().plugin("vfx")
return (await methods.describe({topic:"motion"})).report.details""",requestKey=key())["result"]
    assert detail==rpc["details"]["motion"]==ps
    example=detail["frames"]["example"]["source"]
    assert example==(PLUGIN/"examples/force-frames.psy").read_text()
    preview=c("script.run",source=example,input={},requestKey=key())["result"]
    assert preview==read(args.controls/"instance/preview.json") and len(preview["changes"])==9
    categories=["orbit","vortex","repel","attract","gravity","collide","drag",
                "wind","curlNoise","speedLimit","opacityOverLife"]
    for i,category in enumerate(categories):
        op=dict(type=category,frame="unknown" if i<5 else "instance")
        if category in ("drag","speedLimit"):op["value"]=1
        if category=="gravity":op["value"]=[0,-4,0]
        if category=="opacityOverLife":op["keys"]=[[0,1],[1,0]]
        refusal(lambda:p.cook("create",dict(effect=single(op))),"update.test.frame")
    g=single(dict(type="gravity",frame="instance",value=[1,0,0]))
    refusal(lambda:p.cook("sample",dict(effect=g,emitter="dust",ages=[2])),"instance requires a pose each tick")
    assert c("session.attach")["revision"]==p.rev
    tested=c("plugin.package.test",id="vfx",examples=True)
    assert tested["ok"]
    write(p.out/"tests.json",tested)
    stamp=dict(release=p.release,methods=len(rpc["available"]),guide=["cli","mcp","script.run"],
        example=hashlib.sha256(example.encode()).hexdigest(),changes=len(preview["changes"]),
        rejected=categories,staticSampleRefusal=True,previewOnly=True)
    print("Guide and refusals passed",len(categories),flush=True)
    return write(p.out/"receipt.json",stamp)

def burst(args,label,count,forces):
    p=Project(args.previous if label=="previous" else args.candidate,args.output/f"burst-{count}-{int(forces)}-{label}")
    emitters=[]
    for i in range(16):
        ops=[dict(id="turn",type="orbit",axis=[0,0,1],origin=[0,0,0],strength=2),
             dict(id="pull",type="gravity",value=[0,-2,0])] if forces else []
        if label in ("instance","world"):
            for op in ops:op["frame"]=label
        emitters.append(dict(id=f"ring{i}",capacity=128,render=[dict(type="sprite")],
            spawn=dict(bursts=[dict(time=0,count=count//16)]),shape=dict(type="point",at=[1,0,0]),
            update=ops,init=dict(life=1)))
    plan=p.cook("create",dict(effect=dict(schema=1,id="rings",emitters=emitters)))
    raw=artifact_bytes(p.client,plan["files"]["config"]["id"])
    p.bind(plan)
    # The ownerless instance has a translation of its own.
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=7,position=[3,0,0]))]
    def run():
        return p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=calls))["report"]
    if count>=1024 and forces:
        # The unchanged 0.11.0 guest also exceeds 4M with this many orbits.
        refusal(run,"all fuel consumed")
        return dict(release=p.release,exceededFuel=True)
    guest=run()
    write(p.out/"guest.json",guest)
    assert guest["methods"][0]["result"]["status"]==1
    channels={k:{f:v[f] for f in ("used","digest")} for k,v in guest["channels"].items()}
    assert channels["particles"]["used"]==count*64
    measured=dict(release=p.release,config=hashlib.sha256(raw).hexdigest(),channels=channels,
                  fuel=[h["postPhysics"]["fuel"] for h in guest["hooks"]])
    print("Particles",count,label,measured["fuel"],flush=True)
    return measured

def pressure(args):
    measurements={}
    for label in ["previous","default","world","instance"]:
        measurements[label]=burst(args,label,512,True)
    plain={s:burst(args,s,2048,False) for s in ("previous","default")}
    # Earlier unframed effects close to the per-tick limit must still run.
    near={s:burst(args,s,816,True) for s in ("previous","default","world")}
    assert max(near["default"]["fuel"])<=max(near["previous"]["fuel"])
    excess={n:{s:burst(args,s,n,True) for s in ("previous","default","instance")} for n in (1024,2048)}
    for key in ("config","channels"):
        assert measurements["previous"][key]==measurements["default"][key]==measurements["world"][key]
        assert measurements["world"][key]!=measurements["instance"][key]
        assert plain["previous"][key]==plain["default"][key]
        assert near["previous"][key]==near["default"][key]==near["world"][key]
    return write(args.output/"pressure.json",dict(plain2048=plain,orbitGravity512=measurements,
        nearLimit816=near,orbitGravityOverBudget=excess))

def upgrade(args):
    p=Project(args.previous,args.output/"recook")
    c=p.client
    old=p.release
    new=c("plugin.package.inspect",path=str(args.candidate.resolve()))["release"]["sha256"]
    allow={"vfx":read(PLUGIN/"tests/permissions.json")}
    prev=read(args.controls/"previous/scene.json")
    next_scene=read(args.controls/"instance/scene.json")
    prior=read(args.controls/"previous/native.json")
    corrected=read(args.controls/"instance/native.json")
    assert old==prior["release"] and new==corrected["release"]
    initial=c("script.run",source=with_libraries(here/"owners.psy"),
        input=dict(effect=prev["effect"],gameplay=(here/"owners.game.psy").read_text()),requestKey=key())["result"]
    assert initial["digest"]==prev["digest"]
    origin=p.rev=initial["revision"]
    out=dict(previous=old,candidate=new,commits=[],transitions=[])
    def head():
        return c("session.attach")["revision"]
    def current(source,release,revision):
        record,=c("plugin.documents",id="vfx",document="portal",revision=revision)["rows"]
        assert record["active"] and record["release"]==release and record["digest"]==source
        return record["compiled"]
    expected=current(prev["digest"],old,origin)
    active={}
    def start(name):
        active[name]=[c("run.start",revision=p.rev,seat=0,seed=prior["seed"],requestKey=key())["run"],0]
    def step(name,t):
        slot=active[name]
        row=c("run.step",run=slot[0],expectedTick=slot[1],ticks=t-slot[1],requestKey=key())
        assert row["tick"]==t
        slot[1]=t
        sample=next(pair for pair in (corrected if name=="instance" else prior)["samples"] if pair["tick"]==t-1)
        expected_digest=dict((corrected if name=="instance" else prior)["commits"])[t]
        assert row["digest"]==expected_digest
        actual=c("play.inspect",run=slot[0])["state"]["pair"]
        assert actual=={k:v for k,v in sample.items() if k!="errorM"}
        out["commits"].append(dict(run=name,tick=t,digest=row["digest"],errorM=check(actual)))
    def recook(action,release,document):
        method="plugin.package."+action
        recipe=dict(sha256=release,method="create",document="portal",expected=document)
        dest=dict(to=origin) if action=="rollback" else dict(id="vfx",path=str(args.candidate.resolve()),sha256=new)
        return method,dict(base=p.rev,allow=allow,recook={"vfx":recipe},**dest)
    def apply(action,release):
        method,opts=recook(action,release,prev["digest"])
        before=p.rev
        preview=c(method,dryRun=True,**opts)["details"]["recooked"]["vfx"]
        assert head()==before and preview["compiled"]==expected
        assert preview["config"]["sha256"]==prior["compiled"]
        opts["recook"]["vfx"]["expectedCompiled"]=expected
        opts["requestKey"]=key()
        result=c(method,**opts)
        assert c(method,**opts)==result and result["details"]["recooked"]["vfx"]["compiled"]==expected
        p.rev=result["revision"]
        assert p.rev!=before and p.rev==head() and current(prev["digest"],release,p.rev)==expected
        p.release=release
        out["transitions"].append(dict(action=action,preview=True,retry=True,input=expected,
                                  config=preview["config"]["sha256"]))
    try:
        start("original")
        step("original",26)
        apply("update",new)
        updated=p.rev
        start("upgraded")
        step("upgraded",26)
        p.bind(p.cook("create",dict(effect=next_scene["effect"])),expected=prev["digest"])
        revised=p.rev
        changed=current(next_scene["digest"],new,revised)
        assert changed!=expected
        start("instance")
        step("instance",26)
        method,opts=recook("rollback",old,next_scene["digest"])
        refusal(lambda:c(method,dryRun=True,**opts),"frame")
        assert head()==revised and current(next_scene["digest"],new,revised)==changed
        out["incompatibleRollbackRefused"]=True
        p.bind(p.cook("create",dict(effect=prev["effect"])),expected=next_scene["digest"])
        apply("rollback",old)
        start("rolledBack")
        step("rolledBack",26)
        for t in (72,92,112):
            for name in active:step(name,t)
        assert current(prev["digest"],old,origin)==current(prev["digest"],new,updated)==expected
        assert current(next_scene["digest"],new,revised)==changed
    finally:
        for run,tick in active.values():
            c("run.stop",run=run,expectedTick=tick,requestKey=key())
    print("Upgrade and rollback passed",len(out["commits"]),"queries",flush=True)
    return write(p.out/"receipt.json",out)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("previous","candidate","controls","output"):
        parser.add_argument(name,type=Path)
    parser.add_argument("--only",choices=["discovery","pressure","upgrade"])
    args=parser.parse_args()
    if args.output.exists():parser.error("Choose a fresh output directory")
    for kind in ([args.only] if args.only else ["discovery","pressure","upgrade"]):
        globals()[kind](args)
