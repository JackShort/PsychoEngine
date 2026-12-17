"""Install and exercise a gameplay library on a fresh project, including the sealed Wasm build."""
import argparse
from copy import deepcopy
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client, root


def test(binary,folder,browser):
    folder.mkdir(parents=True,exist_ok=True)
    c=Client(binary,folder/"state")
    c("project.create",path=str(folder/"game"),template="blank",requestKey="new")
    c.session=c("session.open",project=str(folder/"game"),requestKey="open")["session"]
    def head():
        return c("session.attach")["revision"]
    assets=root/"kits/actions"
    manifest=json.loads((assets/"1.0.0.json").read_text())
    name="actions.rules"
    assert manifest["sdk"]["scripts"][name]==(assets/"rules.psy").read_text()
    rev=c("kit.apply",base=head(),manifest=manifest,requestKey="install")["revision"]
    entry=c("sdk.libraries")["libraries"][0]
    assert entry["id"]==name
    def lib(method,*args,budget=100000):
        r=c("sdk.invoke",id=name,method=method,args=args,budget=budget)
        assert r["digest"]==entry["digest"] and r["revision"]==rev
        return r["result"]
    book=json.loads((assets/"example.json").read_text())
    assert lib("inspect",book)==dict(ok=True,issues=[])
    bad=deepcopy(book)
    del bad["locales"]["es"]["ready"]
    lines=bad["dialogues"]["office"]["lines"]
    lines["review"]["choices"]=[dict(id="loop",label="return",next="review")]
    lines["extra"]=deepcopy(lines["welcome"])
    broken=lib("inspect",bad)
    assert not broken["ok"] and {v["code"] for v in broken["issues"]}=={"unreachable","no_exit","locale"},broken
    for method,limit in [("unknown",50000),("inspect",64)]:
        try:
            lib(method,book,budget=limit)
            raise AssertionError("expected a sandbox error")
        except RuntimeError as fault:
            assert "method" in str(fault) if method=="unknown" else "StepExceeded" in str(fault),str(fault)
    initial=lib("initial",book)
    shape=lib("schema",book)
    ledger=initial
    log=[]
    def context(tick):
        return dict(tick=tick,origin=[0,0,0],forward=[0,0,1],permissions=["print"])
    def counter(tick,**kwargs):
        return {**dict(id="desk",action="order",position=[0,0,2],observed=tick,visible=True),**kwargs}
    candidates=[counter(1,id="near"),counter(1,id="alsoNear"),
                counter(1,id="hidden",visible=False,priority=15),
                counter(1,id="behind",position=[0,0,-1]),counter(1,id="far",position=[0,0,4])]
    ranks=lib("rank",book,ledger,context(1),candidates)
    assert ranks["selected"]=="alsoNear"
    assert {v["id"]:v["reason"] for v in ranks["rows"] if not v["ok"]}==dict(hidden="blocked",behind="facing",far="range")
    tick=0
    # Sequential transfers, context redelivery and an expiring hold.
    def act(kind,reason=None,*,delay=1,at_counter=False,overrides=None,**fields):
        nonlocal tick,ledger
        tick+=delay
        context_data=context(tick)
        if at_counter:
            context_data["target"]=counter(tick)
        context_data.update(overrides or {})
        cmd=dict(kind=kind,**fields)
        r=lib("exercise",book,ledger,cmd,context_data)
        if reason is None:
            assert r["reply"]["ok"],r
        else:
            assert not r["reply"]["ok"] and r["reply"]["reason"]==reason,r
            assert r["state"]==ledger,r
        log.append(dict(tick=tick,ctx=context_data,cmd=cmd,reason=reason))
        ledger=r["state"]
    act("open",id="office")
    act("choose","requires",id="offer",turn=1)
    act("reserve","permission",id="order",at_counter=True,overrides={"permissions":[]})
    act("reserve",id="order",at_counter=True)
    act("reserve","insufficient",id="order",at_counter=True)
    act("cancel",token=1)
    assert ledger["stock"]==initial["stock"]
    act("reserve",id="order",at_counter=True)
    act("commit","expired",token=2,at_counter=True,delay=12)
    act("reserve",id="order",at_counter=True)
    act("commit","target_changed",token=3,overrides=dict(target=counter(tick+1,id="another")))
    act("commit","unobserved",token=3,overrides=dict(target=counter(tick-1)))
    act("commit","range",token=3,at_counter=True,overrides=dict(origin=[5,0,0]))
    act("commit","blocked",token=3,overrides=dict(target=counter(tick+1,visible=False)))
    act("commit",token=3,at_counter=True)
    act("commit","stale",token=3,at_counter=True)
    act("reserve",id="seal")
    act("commit",token=4)
    act("reserve","cooldown",id="seal")
    act("advance",id="permit")
    act("choose",id="offer",turn=1)
    view=lib("dialogue",book,ledger,"es",context(tick))
    assert view["text"]=="Ya está firmado." and view["choices"][0]["enabled"]
    act("choose","stale",id="accept",turn=1)
    act("choose",id="accept",turn=2)
    act("advance",id="permit")
    act("advance","completed",id="permit")
    act("open",id="office")
    act("choose",id="offer",turn=4)
    act("choose","already_used",id="accept",turn=5)
    act("choose",id="back",turn=5)
    act("choose",id="leave",turn=6)
    assert ledger["stock"]==dict(tokens=5,paper=0,ticket=1,stamp=1)
    assert ledger["quests"]=={"permit":2}
    assert ledger["uses"]["sign"]==ledger["uses"]["refund"]==1
    assert head()==rev
    # Verify the identical command series on native and Wasm.
    game="const book="+json.dumps(book,ensure_ascii=False)+"\nconst rows="+json.dumps(log)+"""
    const rules=useLibrary("actions.rules")
    return {step(f){
       const row=rows.find(q=>q.tick===f.tick)
       if(row){
          const check=rules.command(book,f.state,row.cmd,{...row.ctx,tick:f.tick})
          if((check.reason||null)!==row.reason)throw new Error("incorrect reply at tick "+f.tick)
          if(check.ok)f.event("accepted",{action:row.cmd.kind})
       }
       return {}
    }}"""
    route=dict(id="service",ticks=tick+2,expect={"state":ledger,
              "events/game.accepted":sum(1 for r in log if not r["reason"])})
    changes=[{"op":"game.set","field":"play","value":{
             "state":initial,"controls":{"move":False},
             "sdk":{"version":1,"libraries":{name:name},"stateSchema":shape}}},
             {"op":"script.set","id":"game","source":game}]
    cooked=c("scene.patch",base=rev,ops=changes,requestKey="set")["revision"]
    job=c("build.create",revision=cooked,requestKey="build")
    run=c("job.wait",job=job["id"])
    assert run["state"]=="succeeded",run
    bid=run["build"]
    c("export.web",path="dist/web",build=bid,requestKey="ship")
    with open(folder/"game/dist/web/manifest.json") as f:
        manifest=json.load(f)
    base=folder/"game/dist/web"
    for item in manifest["files"].values():
        assert b"function inspect(book)" not in (base/item["path"]).read_bytes()
    chain=c("dependencies.walk",build=bid,id="file:scripts/actions.rules.psy")
    assert "chunk:"+bid+"/orders.psbc" in {r["id"] for r in chain["rows"]}
    via=c("script.run",requestKey="check",input=book,source="""
       const reply=await call("sdk.invoke",{id:"actions.rules",method:"inspect",args:[ctx.input]})
       return reply.result
    """)
    assert via["result"]["ok"],via
    evidence={}
    for runner in ["native","browser"] if browser else ["native"]:
        proof=c("route.play",build=bid,route=route,runner=runner,requestKey="replay"+runner)
        assert proof["verdict"]=="pass",str(proof)[:900]
        evidence[runner]=proof["evidence"]
    return dict(build=bid,methods=entry,calls=len(log),checks=[r["reason"] for r in log if r["reason"]],
                final=ledger,ranking=ranks,dialogue=view,evidence=evidence,validation=broken)

if __name__=="__main__":
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    flags.add_argument("--out",type=Path)
    flags.add_argument("--browser",action="store_true")
    args=flags.parse_args()
    folder=args.out or Path(tempfile.mkdtemp(dir=root/"target",prefix="actions-"))
    report=test(args.engine.resolve(),folder.resolve(),args.browser)
    (folder/"receipt.json").write_text(json.dumps(report,indent=2,ensure_ascii=False)+"\n")
    print("Verified",report["build"],report["calls"],"commands",report["evidence"])
