"""Install the inventory kit on a fresh project, exercise it detached and replay the same commands in a game on each runner."""
import argparse
from copy import deepcopy
import json
from pathlib import Path
import tempfile

from kit_bench import Bench, root


def test(binary,folder,browser):
    bench=Bench(binary,folder)
    bench.install("saves")
    bench.install("inventory")
    lib=bench.library("inventory.rules")
    saves=bench.library("saves.slots")
    book=json.loads((root/"kits/inventory/example.json").read_text())
    assert lib("inspect",book)==dict(ok=True,issues=[])
    bad=deepcopy(book)
    bad["items"]["coin"]["stack"]=0
    bad["holders"]["hero"]["start"]["ghost"]=1
    bad["holders"]["merchant"]["worn"]={"pocket":"letter"}
    broken=lib("inspect",bad)
    assert not broken["ok"] and {v["code"] for v in broken["issues"]}=={"item_bounds","item","slot"},broken
    state=lib("initial",book)
    opening=deepcopy(state)
    log=[]
    changes=0
    def act(kind,reason=None,**fields):
        nonlocal state,changes
        cmd=dict(kind=kind,**fields)
        r=lib("exercise",book,state,cmd)
        if reason is None:
            assert r["reply"]["ok"],r
            changes+=sum(1 for e in r["reply"]["events"] if e["kind"]=="inventory.changed")
        else:
            assert not r["reply"]["ok"] and r["reply"]["reason"]==reason,r
            assert r["state"]==state,r
        log.append(dict(tick=len(log)+1,cmd=cmd,reason=reason))
        state=r["state"]
        return r["reply"]
    act("transfer",item="sword",to="hero",**{"from":"chest"})
    act("equip",holder="hero",slot="hand",item="sword")
    act("equip","unfit",holder="hero",slot="belt",item="sword")
    act("equip",holder="hero",slot="belt",item="lantern")
    act("equip","insufficient",holder="hero",slot="hand",item="lantern")
    act("transfer","weight",item="anvil",to="hero",**{"from":"chest"})
    act("transfer",item="herb",count=14,to="hero",**{"from":"chest"})
    act("add","weight",holder="hero",item="herb",count=7)
    part=act("add",holder="hero",item="herb",count=7,partial=True)
    assert part["added"]==6 and part["left"]==1 and part["count"]==20
    act("add","capacity",holder="hero",item="coin",count=300)
    kept=deepcopy(state)
    act("remove",holder="hero",item="herb",count=15)
    act("remove","insufficient",holder="hero",item="herb",count=9)
    act("unequip",holder="hero",slot="hand")
    act("unequip","empty",holder="hero",slot="hand")
    act("transfer","same",item="coin",to="hero",**{"from":"hero"})
    act("transfer","holder",item="coin",to="ghost",**{"from":"hero"})
    act("add","item",holder="hero",item="ghost")
    act("add","quantity",holder="hero",item="coin",count=0)
    act("unequip",holder="hero",slot="belt")
    act("transfer",item="lantern",to="merchant",**{"from":"hero"})
    swap=act("equip",holder="merchant",slot="hand",item="lantern")
    assert swap["previous"]=="sword"
    act("drop","command",holder="hero",item="coin")
    hero=lib("view",book,state,"hero")
    assert hero["slots"]==dict(used=3,limit=5) and hero["weight"]==dict(used=13,limit=30)
    assert [s["item"] for s in hero["stacks"]]==["coin","herb","sword"]
    assert lib("request",book,state,dict(kind="transfer",item="anvil",to="hero",**{"from":"chest"}),["hero"])["reason"]=="reach"
    section=lib("save",state)
    assert lib("restore",book,section)["state"]==state
    heavy=deepcopy(section)
    heavy["data"]["holders"]["hero"]["stacks"].append(dict(item="anvil",count=1))
    assert lib("restore",book,heavy)["reason"]=="weight"
    assert lib("restore",book,dict(section,version=2))["reason"]=="newer"
    costs={m:bench.cost(lib,m,*a) for m,a in dict(
        add=(book,state,"hero","herb",3),transfer=(book,state,"merchant","hero","coin",5),
        view=(book,state,"merchant"),restore=(book,section)).items()}
    assert max(costs.values())<20000,costs
    # Replay the identical command series on native and Wasm, with a slot
    # written after tick 10 and read back once the series ends.
    shape=lib("schema",book)
    store=saves("initial")
    end=len(log)+1
    game="const book="+json.dumps(book)+"\nconst rows="+json.dumps(log)+"""
    const bag=useLibrary("inventory.rules"),saves=useLibrary("saves.slots")
    return {step(f){
       const s=f.state,row=rows.find(q=>q.tick===f.tick)
       if(row){
          const reply=bag.publish(f,bag.command(book,s.inventory,row.cmd))
          if((reply.reason||null)!==row.reason)throw new Error("incorrect reply at tick "+f.tick)
       }
       if(f.tick===10)saves.write(s.saves,"mid",{inventory:bag.save(s.inventory)},{tick:f.tick})
       if(f.tick==="""+str(end)+"""){
          const slot=saves.load(s.saves,"mid",{inventory:bag.contract()})
          s.kept=bag.restore(book,slot.sections.inventory).state
       }
       return {}
    }}"""
    schema=dict(type="object",required=["inventory","saves"],properties=dict(
        inventory=shape,kept=shape,saves=saves("schema",dict(inventory=shape))))
    build=bench.build(game,dict(inventory=opening,saves=store),schema)
    route=dict(id="pack",ticks=end+1,expect={"state/inventory":state,"state/kept":kept,
               "state/saves/slots/0/tick":10,"events/game.inventory.changed":changes})
    evidence=bench.replay(build,route,browser)
    return dict(build=build,calls=len(log),checks=[r["reason"] for r in log if r["reason"]],steps=costs,
                final=state,view=hero,evidence=evidence,validation=broken)


if __name__=="__main__":
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    flags.add_argument("--out",type=Path)
    flags.add_argument("--browser",action="store_true")
    args=flags.parse_args()
    folder=args.out or Path(tempfile.mkdtemp(dir=root/"target",prefix="inventory-"))
    report=test(args.engine.resolve(),folder.resolve(),args.browser)
    (folder/"receipt.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Verified",report["build"],report["calls"],"commands",report["steps"],report["evidence"])
