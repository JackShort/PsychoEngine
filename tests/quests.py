"""Install the quest kit on a fresh project, exercise it detached and replay the same commands in a game on each runner."""
import argparse
from copy import deepcopy
import json
from pathlib import Path
import tempfile

from kit_bench import Bench, root


def test(binary,folder,browser):
    bench=Bench(binary,folder)
    bench.install("saves")
    bench.install("quest")
    lib=bench.library("quest.rules")
    saves=bench.library("saves.slots")
    book=json.loads((root/"kits/quest/example.json").read_text())
    assert lib("inspect",book)==dict(ok=True,issues=[])
    bad=deepcopy(book)
    bad["quests"]["lamp"]["requires"]=["gate"]
    assert [v["code"] for v in lib("inspect",bad)["issues"]]==["cycle"]
    bad=deepcopy(book)
    bad["quests"]["gate"]["requires"]=["ghost"]
    bad["quests"]["rounds"]["stages"][0]["objectives"][0]["optional"]=True
    bad["quests"]["lamp"]["stages"][0]["objectives"][0]["target"]=0
    broken=lib("inspect",bad)
    assert not broken["ok"] and {v["code"] for v in broken["issues"]}=={"requires","unwinnable","target"},broken
    state=lib("initial",book)
    opening=deepcopy(state)
    assert lib("available",book,state)==["lamp","rounds"] and lib("status",book,state,"gate")=="locked"
    log=[]
    seen={}
    def act(tick,kind,refused=None,**fields):
        nonlocal state
        assert not log or tick>log[-1]["tick"]
        cmd=dict(kind=kind,**fields)
        r=lib("exercise",book,state,cmd,tick)
        if refused is None:
            assert r["reply"]["ok"],r
            for e in r["reply"]["events"]:
                seen[e["kind"]]=seen.get(e["kind"],0)+1
        else:
            assert not r["reply"]["ok"] and r["reply"]["reason"]==refused,r
            assert r["state"]==state,r
        log.append(dict(tick=tick,cmd=cmd,reason=refused))
        state=r["state"]
        return r["reply"]
    act(2,"start","locked",quest="gate")
    act(3,"start",quest="lamp")
    act(4,"start","active",quest="lamp")
    act(5,"progress","stage",quest="lamp",objective="keeper")
    act(6,"notify",signal="herb.picked",amount=2)
    kept=deepcopy(state)
    filled=act(11,"notify",signal="herb.picked",amount=5)
    assert [e["kind"] for e in filled["events"]]==["quest.progress","quest.stage"]
    assert act(12,"notify",signal="oil.found")["matched"]==0
    done=act(13,"progress",quest="lamp",objective="keeper")
    assert done["completed"]==["lamp"] and done["rewards"]==[dict(quest="lamp",reward=dict(coin=20))]
    act(14,"start","completed",quest="lamp")
    act(15,"start",quest="gate")
    act(16,"notify",signal="guard.alerted")
    lost=act(17,"notify",signal="guard.alerted")
    assert lost["failed"]==["gate"] and lost["events"][-1]["detail"]==dict(quest="gate",reason="alarm")
    act(18,"start","failed",quest="gate")
    act(20,"start",quest="rounds")
    assert act(21,"notify",signal="post.checked",amount=2)["completed"]==["rounds"]
    act(22,"start",quest="rounds")
    act(23,"abandon",quest="rounds")
    act(24,"abandon","inactive",quest="rounds")
    act(30,"start",quest="rounds")
    assert lib("describe",book,state,"rounds",40)["remaining"]==40
    assert act(79,"expire")["failed"]==[]
    assert act(80,"expire")["failed"]==["rounds"]
    act(81,"start",quest="rounds")
    act(82,"fail",quest="rounds",reason="caught")
    act(83,"dance","command",quest="rounds")
    rows=lib("journal",book,state)
    assert [(r["quest"],r["status"],r["runs"],r["reason"]) for r in rows]==[
        ("gate","failed",0,"alarm"),("lamp","completed",1,""),("rounds","failed",1,"caught")]
    section=lib("save",state)
    assert lib("restore",book,section)["state"]==state
    wrong=deepcopy(section)
    wrong["data"]["quests"]["lamp"]["counts"]["herbs"]=9
    assert lib("restore",book,wrong)["reason"]=="quantity"
    assert lib("restore",book,dict(section,version=2))["reason"]=="newer"
    costs={m:bench.cost(lib,m,*a) for m,a in dict(
        notify=(book,kept,"herb.picked",1,7),expire=(book,kept,90),
        journal=(book,state),restore=(book,section)).items()}
    assert max(costs.values())<20000,costs
    # Replay the identical command series on native and Wasm, with a slot
    # written after tick 10 and read back once the series ends.
    shape=lib("schema",book)
    end=log[-1]["tick"]+1
    game="const book="+json.dumps(book)+"\nconst rows="+json.dumps(log)+"""
    const quests=useLibrary("quest.rules"),saves=useLibrary("saves.slots")
    return {step(f){
       const s=f.state,row=rows.find(q=>q.tick===f.tick)
       if(row){
          const reply=quests.publish(f,quests.command(book,s.quests,row.cmd,f.tick))
          if((reply.reason||null)!==row.reason)throw new Error("incorrect reply at tick "+f.tick)
       }
       if(f.tick===10)saves.write(s.saves,"mid",{quest:quests.save(s.quests)},{tick:f.tick})
       if(f.tick==="""+str(end)+"""){
          const slot=saves.load(s.saves,"mid",{quest:quests.contract()})
          s.kept=quests.restore(book,slot.sections.quest).state
       }
       return {}
    }}"""
    schema=dict(type="object",required=["quests","saves"],properties=dict(
        quests=shape,kept=shape,saves=saves("schema",dict(quest=shape))))
    build=bench.build(game,dict(quests=opening,saves=saves("initial")),schema)
    expect={"state/quests":state,"state/kept":kept,"state/saves/slots/0/tick":10}
    expect.update({"events/game."+kind:total for kind,total in seen.items()})
    evidence=bench.replay(build,dict(id="journal",ticks=end+1,expect=expect),browser)
    return dict(build=build,calls=len(log),checks=[r["reason"] for r in log if r["reason"]],steps=costs,
                events=seen,journal=rows,evidence=evidence,validation=broken)


if __name__=="__main__":
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    flags.add_argument("--out",type=Path)
    flags.add_argument("--browser",action="store_true")
    args=flags.parse_args()
    folder=args.out or Path(tempfile.mkdtemp(dir=root/"target",prefix="quests-"))
    report=test(args.engine.resolve(),folder.resolve(),args.browser)
    (folder/"receipt.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Verified",report["build"],report["calls"],"commands",report["steps"],report["evidence"])
