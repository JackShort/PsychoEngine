"""Standalone native contract for atomic upgrades. Runs against two fresh projects only."""
import argparse,base64,hashlib,json,os,sys
from pathlib import Path

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("previous",type=Path)
parser.add_argument("candidate",type=Path)
parser.add_argument("controls",type=Path,help="The paired exports and presentation controls")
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
summary={}
def blob(value):
    raw=base64.b64decode(value,validate=True)
    return dict(bytes=len(raw),sha256=hashlib.sha256(raw).hexdigest())
def current(c,edition,revision=None):
    opts={"revision":revision} if revision else {}
    game=c("project.inspect",**opts)["game"]
    lock=game["packageLock"]["vfx"]
    play=game["play"]
    doc,=c("plugin.documents",id="vfx",document="receivers",**opts)["rows"]
    data=play["pluginInputs"]["vfx"]
    assert lock["version"]==pins[edition]["version"] and doc["release"]==pins[edition]["sha256"]
    assert play["extensionRequirements"]["vfx"]["input"] and doc["active"]
    assert data["digest"]==doc["compiled"]
    return dict(requirements=play["extensionRequirements"],doc=doc["digest"],input=data["digest"],
                config=blob(data["data"]),buffers={k:blob(v) for k,v in data.get("buffers",{}).items()})

def timeline(c,revision,keep):
    start=c("run.start",revision=revision,seat=0,seed=17,requestKey=key())
    tick=0
    def sample(goal):
        nonlocal tick
        row=c("run.step",run=start["run"],expectedTick=tick,ticks=goal-tick,requestKey=key())
        tick=row["tick"]
        assert tick==goal
        return row["digest"]
    keep.append(lambda:c("run.stop",run=start["run"],expectedTick=tick,requestKey=key()))
    return sample

def prove(role):
    p=Project(args.previous,run/role,engine)
    c=p.client
    source=with_libraries(PLUGIN/"tests/decals.psy")
    authored=c("script.run",source=source,input=dict(bare=True,held=True,auxiliary=args.auxiliary),requestKey=key())["result"]
    p.rev=authored["revision"]
    if role=="filtered":
        effect=authored["effect"]
        effect["emitters"][0]["render"][0]["materialFilter"]=dict(version=1,mode="allow",ids=[2])
        p.bind(p.cook("create",dict(effect=effect)),expected=authored["digest"])
    head=lambda:c("session.attach")["revision"]
    base=origin=p.rev
    initial=current(c,"previous")
    currentSet,otherSet=("auxiliary","pair") if args.auxiliary else ("pair","auxiliary")
    independent=read(args.controls/currentSet/"previous/transitions.json")["games"][role]
    assert initial["input"]==independent["inputDigest"] and initial["doc"]==independent["source"]
    assert initial["config"]["sha256"]==independent["config"]
    assert initial["buffers"]=={k:blob(v) for k,v in independent["buffers"].items()}
    sizes={"looks":800} if args.auxiliary else {}
    if role=="filtered":sizes["surfaces"]=576
    assert {k:v["bytes"] for k,v in initial["buffers"].items()}==sizes
    # A digest for this exact policy with the opposite presentation selection.
    incomplete=read(args.controls/otherSet/"previous/transitions.json")["games"][role]["inputDigest"]
    assert initial["input"]!=incomplete
    result=dict(role=role,origin=origin,initial=initial,steps=[],sdk=p.sdk)
    keep=[]
    try:
        control=timeline(c,origin,keep)
        expected=[control(t) for t in [8,15,32]]
        first=timeline(c,origin,keep)
        assert first(8)==expected[0]
        result["reference"]={str(t):d for t,d in zip([8,15,32],expected)}
        source_pin="previous"
        for op,dest,we in [("update","candidate",dict(path=str(args.candidate.resolve()),id="vfx",sha256=pins["candidate"]["sha256"])),
                           ("rollback","previous",dict(to=origin))]:
            method="plugin.package."+op
            recipe=dict(sha256=pins[dest]["sha256"],method="create",document="receivers",expected=initial["doc"])
            def request(spec):
                return dict(base=base,allow=allow,recook={"vfx":spec},**we)
            preview=c(method,dryRun=True,**request(recipe))
            write(run/role/(op+"-preview.json"),preview)
            assert head()==base and current(c,source_pin)==initial
            plan=preview["details"]["recooked"]["vfx"]
            assert plan["sha256"]==recipe["sha256"]
            assert plan["digest"]==initial["doc"] and plan["compiled"]==initial["input"]
            assert plan["config"]==initial["config"]
            # A recipe with no optional products may report a null buffer map.
            assert {k:{"bytes":v["bytes"],"sha256":v["sha256"]} for k,v in (plan.get("buffers") or {}).items()}==initial["buffers"]
            try:
                c(method,dryRun=True,**request(dict(recipe,expectedCompiled=incomplete)))
            except RuntimeError as err:
                reason=str(err)[:420]
                assert "compil" in reason.lower() or "digest" in reason.lower(),reason
            else:
                raise AssertionError("accepted a digest from another presentation selection")
            assert head()==base and current(c,source_pin)==initial
            req=request(dict(recipe,expectedCompiled=plan["compiled"]))
            tested=c(method,dryRun=True,**req)
            assert head()==base and tested["details"]["recooked"]["vfx"]["compiled"]==plan["compiled"]
            req["requestKey"]=key()
            applied=c(method,**req)
            assert applied==c(method,**req)
            assert applied["details"]["recooked"]["vfx"]["compiled"]==plan["compiled"]
            version=applied["revision"]
            assert version!=base and head()==version
            assert current(c,source_pin,base)==current(c,dest)==initial
            assert c("plugin.package.test",id="vfx",examples=True)["ok"]
            if op=="update":
                second=timeline(c,version,keep)
                assert second(8)==expected[0]
                values=[first(15),second(15)]
                assert values==[expected[1]]*2
                tick=15
            else:
                third=timeline(c,version,keep)
                assert third(8)==expected[0] and third(15)==expected[1]
                values=[first(32),second(32),third(32)]
                assert values==[expected[2]]*3
                tick=32
            result["steps"].append(dict(op=op,source=base,revision=version,version=pins[dest]["version"],
                incompleteInput=incomplete,refusal=reason,retry=True,tick=tick,digests=values,reviewCount=len(allow["vfx"])))
            print(role,op,pins[dest]["version"],sizes,tick,values[0][:16],flush=True)
            base=version
            source_pin=dest
    finally:
        for stop in reversed(keep):stop()
    return result

for role in ("plain","filtered"):
    summary[role]=prove(role)
    write(run/"result.json",summary)
assert summary["plain"]["reference"]==summary["filtered"]["reference"]
print("Both documents, all products, pinned runs, retries and required inputs passed")
