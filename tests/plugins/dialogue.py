"""Install the dialogue kit with the kits it reads, exercise a conversation detached, then play the example game on each runner and carry its save slot to a second run."""
import argparse
from copy import deepcopy
import json
from pathlib import Path
import tempfile

from kit_bench import Bench, root, ui


def test(binary,folder,browser):
    bench=Bench(binary,folder)
    for kit in ["saves","inventory","quest","dialogue"]:
        bench.install(kit)
    lib=bench.library("dialogue.rules")
    bag=bench.library("inventory.rules")
    quest=bench.library("quest.rules")
    saves=bench.library("saves.slots")
    items,tasks,book=(json.loads((root/"kits"/kit/"example.json").read_text()) for kit in ["inventory","quest","dialogue"])
    others=dict(inventory=items,quests=tasks)
    assert lib("inspect",book,others)==dict(ok=True,issues=[])
    bad=deepcopy(book)
    del bad["locales"]["es"]["buy"]
    bad["dialogues"]["keeper"]["nodes"]["warned"]["next"]="warned"
    bad["dialogues"]["keeper"]["nodes"]["thanks"]["choices"][0]["effects"]=[dict(start=dict(quest="ghost"))]
    broken=lib("inspect",bad,others)
    assert not broken["ok"] and [(v["code"],v["path"]) for v in broken["issues"]]==[
        ("locale","keeper.shop.buy.es"),("quest","keeper.thanks.gate.effects.0"),("no_exit","keeper.warned")],broken
    opening=dict(talk=lib("initial",book),inventory=bag("initial",items),quests=quest("initial",tasks))
    now=deepcopy(opening)
    log=[]
    seen={}
    def note(reply):
        for e in reply["events"]:
            seen[e["kind"]]=seen.get(e["kind"],0)+1
    def act(kind,refused=None,**fields):
        """One player request, mirrored the way the example game handles it."""
        tick=len(log)+2
        cmd=dict(kind=kind,**fields)
        if kind=="choose":
            cmd.setdefault("turn",now["talk"]["turn"])
        world=dict(tick=tick,inventory=dict(book=items,state=now["inventory"]),quests=dict(book=tasks,state=now["quests"]))
        r=lib("exercise",book,now["talk"],cmd,world)
        after=dict(talk=r["state"],inventory=r["inventory"],quests=r["quests"])
        if refused is None:
            assert r["reply"]["ok"],r["reply"]
            note(r["reply"])
            for paid in r["reply"]["rewards"]:
                for item,count in sorted(paid["reward"].items()):
                    got=bag("exercise",items,after["inventory"],dict(kind="add",holder="hero",item=item,count=count,partial=True))
                    after["inventory"]=got["state"]
                    note(got["reply"])
        else:
            assert not r["reply"]["ok"] and r["reply"]["reason"]==refused,r["reply"]
            assert after==now,"a refused request changed state"
        log.append(dict(tick=tick,event=dict(type="dialogue",**cmd),reason=refused))
        now.update(after)
        return r["reply"]
    def line(locale="en"):
        world=dict(tick=0,inventory=dict(book=items,state=now["inventory"]),quests=dict(book=tasks,state=now["quests"]))
        return lib("view",book,now["talk"],locale,world)
    act("choose","stale",choice="ask",turn=0)
    assert act("open",dialogue="keeper")["node"]=="greet"
    act("open","busy",dialogue="keeper")
    assert [c["label"] for c in line("es")["choices"]]==["¿Qué le pasa al farol?","Enséñame lo que vendes.","Adiós."]
    act("choose",choice="ask")
    act("choose","stale",choice="accept",turn=1)
    started=act("choose",choice="accept")
    assert [e["kind"] for e in started["events"]]==["dialogue.chosen","quest.started","dialogue.line"]
    assert act("choose",choice="continue")["closed"]
    assert act("open",dialogue="keeper")["node"]=="waiting"
    assert [(c["id"],c["reason"]) for c in line()["choices"]]==[("deliver","stage"),("trade",""),("leave","")]
    act("choose","stage",choice="deliver")
    act("choose",choice="trade")
    act("choose",choice="buy")
    act("choose",choice="buy")
    saved=len(log)+2
    log.append(dict(tick=saved,event=None,reason=None))
    kept=deepcopy(now)
    act("choose",choice="buy")
    assert line()["node"]=="shop" and quest("stage",tasks,now["quests"],"lamp")=="deliver"
    act("choose",choice="back")
    act("close","closed")
    act("open",dialogue="keeper")
    paid=act("choose",choice="deliver")
    assert paid["rewards"]==[dict(quest="lamp",reward=dict(coin=20))]
    assert bag("count",items,now["inventory"],"hero","coin")==26 and bag("count",items,now["inventory"],"merchant","herb")==20
    assert [c["id"] for c in line()["choices"]]==["gate","gift","leave"]
    act("choose",choice="gift")
    act("choose","flag",choice="gift")
    act("choose",choice="gate")
    assert quest("status",tasks,now["quests"],"gate")=="active" and now["talk"]["flags"]==dict(gifted=True,met=True)
    section=lib("save",now["talk"])
    assert lib("restore",book,section)["state"]==now["talk"]
    wrong=deepcopy(section)
    wrong["data"]["node"]="cellar"
    assert lib("restore",book,wrong)["reason"]=="node"
    assert lib("restore",book,dict(section,version=2))["reason"]=="newer"
    at=dict(tick=9,inventory=dict(book=items,state=kept["inventory"]),quests=dict(book=tasks,state=kept["quests"]))
    costs={m:bench.cost(lib,m,*a) for m,a in dict(
        view=(book,kept["talk"],"en",at),choose=(book,kept["talk"],"buy",kept["talk"]["turn"],at),
        restore=(book,section),inspect=(book,others)).items()}
    assert max(costs[m] for m in ["view","choose","restore"])<30000 and costs["inspect"]<200000,costs
    # Play the same requests through the example game on native and Wasm. A
    # slot written in the shop is loaded after the errand is finished, and the
    # last purchase is then made again from the restored line.
    now.update(deepcopy(kept))
    back=len(log)+2
    log.append(dict(tick=back,event=None,reason=None))
    act("choose",choice="buy")
    game="\n".join(["const items="+json.dumps(items),"const tasks="+json.dumps(tasks),"const book="+json.dumps(book),
                    (root/"kits/dialogue/example.psy").read_text()])
    shapes=dict(inventory=bag("schema",items),quest=quest("schema",tasks),dialogue=lib("schema",book))
    schema=dict(type="object",required=["inventory","quests","talk","saves","locale","last"],properties=dict(
        inventory=shapes["inventory"],quests=shapes["quest"],talk=shapes["dialogue"],saves=saves("schema",shapes),
        locale=dict(type="string",maxLength=8),last=dict(type="string",maxLength=32)))
    start=dict(opening,saves=saves("initial"),locale="en",last="")
    build=bench.build(game,start,schema)
    request=dict(type="saves")
    commands=[ui(row["event"],row["tick"]) for row in log if row["event"]]
    commands+=[ui(request,saved,kind="write",slot="stall",label="At the stall"),ui(request,back,kind="load",slot="stall")]
    commands.sort(key=lambda c:c["tick"])
    assert len({c["tick"] for c in commands})==len(commands)
    for kind in ["dialogue.restored","inventory.restored","quest.restored","saves.written","saves.loaded"]:
        seen[kind]=seen.get(kind,0)+1
    expect={"state/talk":now["talk"],"state/inventory":now["inventory"],"state/quests":now["quests"],"state/last":"ok",
            "state/saves/slots/0/tick":saved,"ui/line/node":"shop","ui/line/text":"Two coins a herb.","ui/journal/1/stage":"deliver"}
    expect.update({"events/game."+kind:total for kind,total in seen.items()})
    evidence=bench.replay(build,dict(id="keeper",ticks=back+2,seat=0,commands=commands,expect=expect),browser)
    # The slot leaves one run as a document and puts all three kits back in a
    # second run, whose recording then replays on its own.
    a=bench.start(build=build)
    tick=0
    for command in [c for c in commands if c["tick"]<=saved]:
        if command["tick"]-1>tick:
            tick=bench.step(a,tick,command["tick"]-1-tick)
        tick=bench.send(a,tick,*command["input"]["uiEvents"])
    tick=bench.send(a,tick,dict(request,kind="exportSlot",slot="stall"))
    carried=bench.inspect(a)["ui"]["document"]
    assert sorted(carried["sections"])==["dialogue","inventory","quest"]
    b=bench.start(build=build)
    tick=bench.send(b,0,dict(request,kind="importSlot",document=carried))
    tick=bench.send(b,tick,dict(request,kind="load",slot="stall"))
    resumed=bench.inspect(b)
    assert resumed["state"]["last"]=="ok" and resumed["ui"]["line"]["node"]=="shop"
    assert {k:resumed["state"][k] for k in kept}==kept
    tick=bench.send(b,tick,dict(type="dialogue",kind="choose",choice="buy",turn=kept["talk"]["turn"]))
    final=bench.inspect(b)["state"]
    now["talk"]["history"][-1]["tick"]=tick
    assert {k:final[k] for k in now}==now
    record=bench.recording(b)
    c=bench.start(build=build,recording=record)
    assert bench.recording(c)==record and bench.inspect(c)["state"]==final
    return dict(build=build,calls=len([r for r in log if r["event"]]),checks=[r["reason"] for r in log if r["reason"]],steps=costs,events=seen,
                document=carried,evidence=evidence,replayed=record["digest"],validation=broken)


if __name__=="__main__":
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    flags.add_argument("--out",type=Path)
    flags.add_argument("--browser",action="store_true")
    args=flags.parse_args()
    folder=args.out or Path(tempfile.mkdtemp(dir=root/"target",prefix="dialogue-"))
    report=test(args.engine.resolve(),folder.resolve(),args.browser)
    (folder/"receipt.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Verified",report["build"],report["calls"],"requests",report["steps"],report["evidence"])
