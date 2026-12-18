"""Install the saves kit on a fresh project, exercise slots detached, in native and browser routes, and across two runs."""
import argparse
from copy import deepcopy
import json
from pathlib import Path
import tempfile

from kit_bench import Bench, root, ui


def test(binary,folder,browser):
    bench=Bench(binary,folder)
    bench.install("saves")
    lib=bench.library("saves.slots")
    store=lib("initial",dict(slots=2,bytes=512))
    assert store==dict(format=1,serial=0,limit=dict(slots=2,bytes=512),slots=[])
    log=[]
    def purse(coins,**extra):
        return dict(tick=coins,sections=dict(purse=dict(version=1,data=dict(coins=coins))),**extra)
    def act(kind,reason=None,ctx=None,**fields):
        nonlocal store
        cmd=dict(kind=kind,**fields)
        r=lib("exercise",store,cmd,ctx or {})
        if reason is None:
            assert r["reply"]["ok"],r
        else:
            assert not r["reply"]["ok"] and r["reply"]["reason"]==reason,r
            assert r["state"]==store,r
        log.append(dict(cmd=cmd,reason=reason))
        store=r["state"]
        return r["reply"]
    first=act("write",ctx=purse(3),slot="river",label="By the river")
    assert first["created"] and first["serial"]==1 and first["events"][0]["kind"]=="saves.written"
    act("write",ctx=purse(5),slot="camp")
    again=act("write",ctx=purse(8),slot="river")
    assert not again["created"] and again["serial"]==3
    act("write","full",ctx=purse(1),slot="third")
    act("write","name",ctx=purse(1),slot="no spaces")
    act("write","sections",ctx=dict(tick=1,sections={}),slot="camp")
    act("write","section",ctx=dict(tick=1,sections=dict(purse=dict(version=0,data={}))),slot="camp")
    act("write","size",ctx=dict(tick=1,sections=dict(purse=dict(version=1,data=dict(note="x"*600)))),slot="camp")
    act("load","missing",slot="lost")
    act("remove","missing",slot="lost")
    act("erase","command",slot="camp")
    rows=lib("list",store)
    assert [(r["name"],r["label"],r["tick"],r["serial"]) for r in rows]==[("camp","",5,2),("river","By the river",8,3)]
    view=lib("view",store)
    assert view["latest"]=="river" and view["free"]==0 and view["count"]==2
    loaded=act("load",ctx=dict(contract=dict(purse=dict(version=1))),slot="river")
    assert loaded["sections"]==dict(purse=dict(version=1,data=dict(coins=8))) and loaded["migrated"]==[]
    # A reader two versions ahead converts the stored section one step at a time.
    old=dict(version=1,data=dict(gold=4,scratch=True))
    steps=[dict({"from":1},to=2,rename=dict(gold="coins"),remove=["scratch"]),
           dict({"from":2},to=3,defaults=dict(gems=0,coins=99))]
    assert lib("upgrade",old,dict(version=3,migrations=steps))==dict(ok=True,version=3,data=dict(coins=4,gems=0),**{"from":1})
    assert lib("upgrade",old,dict(version=3,migrations=steps[:1]))["reason"]=="migration"
    assert lib("upgrade",dict(version=4,data={}),dict(version=3))["reason"]=="newer"
    act("remove",slot="camp")
    act("write",ctx=dict(tick=9,sections=dict(purse=old)),slot="old")
    moved=act("load",ctx=dict(contract=dict(purse=dict(version=3,migrations=steps))),slot="old")
    assert moved["sections"]["purse"]==dict(version=3,data=dict(coins=4,gems=0))
    assert moved["migrated"]==[dict(id="purse",to=3,**{"from":1})]
    document=act("exportSlot",slot="old")["document"]
    assert document["format"]==1 and document["bytes"]==len(json.dumps(document["sections"],separators=(",",":")))
    edited=deepcopy(document)
    edited["sections"]["purse"]["data"]["gold"]=400
    newer=dict(document,format=2)
    act("importSlot","exists",document=document)
    act("importSlot","damaged",document=edited,overwrite=True)
    act("importSlot","newer",document=newer,overwrite=True)
    act("importSlot","document",document=dict(document,owner="someone"),overwrite=True)
    act("importSlot",document=document,overwrite=True)
    shape=lib("schema",dict(purse=dict(type="object",properties=dict(coins=dict(type="integer",minimum=0)))),dict(slots=2))
    costs={m:bench.cost(lib,m,*a) for m,a in dict(write=(store,"river",purse(8)["sections"],dict(tick=8)),
           load=(store,"river",dict(purse=dict(version=1))),exportSlot=(store,"river"),list=(store,)).items()}
    assert max(costs.values())<5000,costs
    # The example game saves a purse on request. Replay one route on each runner.
    game=(root/"kits/saves/example.psy").read_text()
    opening=dict(coins=0,last="",saves=lib("initial",dict(slots=2)))
    schema=dict(type="object",required=["coins","last","saves"],properties=dict(
        coins=dict(type="integer",minimum=0),last=dict(type="string",maxLength=32),saves=shape))
    build=bench.build(game,opening,schema)
    request=dict(type="saves")
    route=dict(id="purse",ticks=14,seat=0,commands=[
        ui(request,5,kind="write",slot="camp",label="Camp"),
        ui(request,11,kind="load",slot="camp"),
        ui(request,12,kind="load",slot="nowhere")],
        expect={"state/coins":15+12+13+14,"state/last":"missing","state/saves/slots/0/tick":5,
                "ui/saves/latest":"camp","events/game.saves.written":1,"events/game.saves.loaded":1})
    evidence=bench.replay(build,route,browser)
    # A slot leaves one run as a document and enters a second run as recorded input.
    a=bench.start(build=build)
    tick=bench.step(a,0,4)
    tick=bench.send(a,tick,dict(request,kind="write",slot="camp",label="Camp"))
    tick=bench.step(a,tick,5)
    tick=bench.send(a,tick,dict(request,kind="exportSlot",slot="camp"))
    seen=bench.inspect(a)
    carried=seen["ui"]["document"]
    assert carried["sections"]["purse"]["data"]["coins"]==15 and seen["state"]["coins"]==66
    b=bench.start(build=build)
    tick=bench.step(b,0,2)
    tick=bench.send(b,tick,dict(request,kind="importSlot",document=carried))
    tick=bench.send(b,tick,dict(request,kind="load",slot="camp"))
    final=bench.inspect(b)["state"]
    assert final["coins"]==15 and final["last"]=="ok" and final["saves"]["slots"][0]["label"]=="Camp"
    saved=bench.recording(b)
    c=bench.start(build=build,recording=saved)
    assert bench.recording(c)==saved and bench.inspect(c)["state"]==final
    return dict(build=build,calls=len(log),checks=[r["reason"] for r in log if r["reason"]],steps=costs,
                document=carried,evidence=evidence,replayed=saved["digest"])


if __name__=="__main__":
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    flags.add_argument("--out",type=Path)
    flags.add_argument("--browser",action="store_true")
    args=flags.parse_args()
    folder=args.out or Path(tempfile.mkdtemp(dir=root/"target",prefix="saves-"))
    report=test(args.engine.resolve(),folder.resolve(),args.browser)
    (folder/"receipt.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Verified",report["build"],report["calls"],"commands",report["evidence"])
