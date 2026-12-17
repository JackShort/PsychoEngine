"""Compile a fresh particleSpawn function through the public plugin and inspect captures."""
from pathlib import Path
import argparse
import copy
import hashlib
import json

from project import Project, artifact_bytes, build, key, with_libraries, write


def script(p, source, inputs):
    return p.client("script.run", source=source, input=inputs, requestKey=key())["result"]


def workflow(p, topic, filename):
    text=p.cook("describe",dict(topic=topic))["report"]["details"]["source"]
    assert text==(p.package/"examples"/filename).read_text()
    return text


def prepare(p):
    program=workflow(p,"birth","rosette.psy")
    design=script(p,program,{})
    assert design["revision"]==p.rev
    write(p.out/"design.json",design)
    trace,variant=design["trace"],design["variant"]
    assert trace["trace"]==[trace["trace"][0]] and trace["ordinal"]==7
    assert trace["trace"][0]["birthRandom"]==variant["trace"][0]["birthRandom"]
    assert trace["result"]["position"]!=variant["result"]["position"]
    assert trace["result"]["lanes"]==variant["result"]["lanes"]
    assert design["parameters"][0]["changes"]["affects"]=="new"
    portable=json.loads(artifact_bytes(p.client,design["asset"]))
    assert portable["digest"]==design["digest"]
    write(p.out/"portable.json",portable)
    effect=design["effect"]
    cooked=p.cook("previewBirth",dict(effect=portable,seed=31,emitter="petals",ordinal=7),save="compiled")
    assert cooked["report"]["digest"]==design["digest"]
    assert cooked["report"]["birthSample"]==trace
    assert cooked["report"]["modules"][0]["reads"] and cooked["report"]["modules"][0]["sourceMap"]
    # Supply an alternate authored function. Retain its distinct behavior and content identity.
    changed=effect["modules"][0]["source"].replace("0.71*petal","0.71*petal*petal")
    alternate=script(p,program,dict(source=changed))
    assert alternate["digest"]!=design["digest"]
    assert trace["result"]["position"]!=alternate["trace"]["result"]["position"]
    write(p.out/"alternate.json",alternate)
    refusals=[]
    for bad in ["function bloom(p,inputs,dt){while(true){}}",
                "function bloom(p,inputs,dt){return {position:p.missing}}"]:
        try:script(p,program,dict(source=bad))
        except RuntimeError as exc:
            assert "source:1:" in str(exc),str(exc)
            refusals.append(str(exc))
        else:raise AssertionError("accepted unsafe program")
    assert p.client("session.attach")["revision"]==p.rev
    write(p.out/"refusals.json",refusals)
    assert not p.client("plugin.documents")["rows"]
    print("Prepared",design["digest"],"and alternate",alternate["digest"],flush=True)


def pressure(p):
    design=json.loads((p.out/"design.json").read_bytes())
    effect=copy.deepcopy(design["effect"])
    effect["emitters"]=effect["emitters"][:1]
    e=effect["emitters"][0]
    e["capacity"]=2048
    e["spawn"].update(rate=0,bursts=[dict(time=0,count=2048)])
    cooked=p.cook("create",dict(effect=effect))
    stats=cooked["report"]["emitters"][0]["spawnPrograms"]
    p.bind(cooked)
    report=p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=[
        dict(tick=1,method="play",args=dict(request=1,seed=31))]))["report"]
    live=report["channels"]["particles"]["used"]//64
    fuel=[row["postPhysics"]["fuel"] for row in report["hooks"]]
    assert live==stats["maxBirthsIfAlone"] and max(fuel)<4_000_000
    trial=p.cook("report",dict(effect=effect,seed=31,seconds=.05))["report"]["measurement"]["emitters"]["petals"]
    assert trial["live"]==live and trial["birthLimited"]==2048-live
    # After the programmed rows spend the available credits, an ordinary
    # emitter must still be able to fill the rest of the shared pool.
    e["capacity"]=live
    count=2048-live
    effect["emitters"].append(dict(id="regular",capacity=count,init=dict(life=2),
        spawn=dict(bursts=[dict(time=0,count=count)]),render=[dict(type="sprite")]))
    p.bind(p.cook("create",dict(effect=effect)),expected=cooked["report"]["digest"])
    mixed=p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=[
        dict(tick=1,method="play",args=dict(request=1,seed=31))]))["report"]
    assert mixed["channels"]["particles"]["used"]==2048*64
    mixed_fuel=[row["postPhysics"]["fuel"] for row in mixed["hooks"]]
    assert max(mixed_fuel)<4_000_000
    write(p.out/"pressure.json",dict(live=live,fuel=fuel,stats=stats,trial=trial,guest=report,
                                     mixed=mixed,mixedFuel=mixed_fuel))
    print("Programmed burst",live,"of 2048",fuel,"mixed",mixed_fuel,flush=True)


def sweep(p,profile):
    measured=workflow(p,"visibility","visibility.psy")
    design=json.loads((p.out/"design.json").read_bytes())
    assert p.rev==design["revision"]
    params=design["visibility"]
    params["settings"]["profile"]=profile
    def capture(label,**opts):
        options={**params,**opts}
        data=script(p,measured,options)
        write(p.out/f"{profile}-{label}.json",data)
        assert data["revision"]==p.rev and data["source"]==design["digest"]
        assert data["profile"]["quality"]==profile
        assert data["input"]["committed"] is False
        for index,s in enumerate(data["shots"]):
            assert s["tick"]==(30,60)[index] and s["live"]==s["tick"]*2
            assert s["control"]["sha256"]==s["sha256"]
            for channel in ("depthPassed","positiveWeight"):
                assert s["wholeDraw"][channel]==s["coverage"][channel]
            assert s["coverage"]["positiveWeight"]["pixels"]>0
            assert s["rows"][0]["id"]==s["queries"][1]["id"]
            assert s["queries"][1]["ordinal"]==0
        print(profile,label,[(s["tick"],s["live"],s["coverage"]["positiveWeight"]["pixels"])
                             for s in data["shots"]],flush=True)
        return data
    normal=capture("normal")
    assert normal["unit"]=="outgoing segment" and normal["draw"]=="radiant"
    alternate=capture("edit",edits=[dict(tick=31,param="radius",value=.46)])
    pollen=capture("points",emitter="pollen",draw="glow")
    a,b=normal["shots"],alternate["shots"]
    assert a[0]["sha256"]==b[0]["sha256"] and a[1]["sha256"]!=b[1]["sha256"]
    assert a[1]["coverage"]["positiveWeight"]["pixels"]>b[1]["coverage"]["positiveWeight"]["pixels"]
    assert a[1]["queries"][1]==b[1]["queries"][1]
    assert [v["sha256"] for v in a]==[v["sha256"] for v in pollen["shots"]]
    assert p.client("session.attach")["revision"]==p.rev
    assert not p.client("plugin.documents")["rows"]


def save_image(p,name,image,sha):
    raw=artifact_bytes(p.client,image,"image/png")
    assert hashlib.sha256(raw).hexdigest()==sha
    (p.out/name).write_bytes(raw)


def verify(p,profile):
    files=[]
    for label in ("normal","edit","points"):
        record=json.loads((p.out/f"{profile}-{label}.json").read_bytes())
        for s in record["shots"]:
            for part,item in [("image",s),("hits",s["coverage"])]:
                filename=f"{profile}-{label}-{s['tick']}-{part}.png"
                save_image(p,filename,item["image"],item["sha256"])
                files.append(filename)
            row=s["queries"][1]
            sample=p.cook("previewBirth",dict(effect=json.loads((p.out/"portable.json").read_bytes()),
                emitter=record["emitter"],ordinal=0,seed=31))["report"]["birthSample"]["result"]
            for field in ("position","previous","tint","velocity"):
                assert max(abs(x-y) for x,y in zip(sample[field],row[field]))<1e-5,(sample,row)
            assert abs(sample["lanes"][0]-row["attributes"][0])<1e-5
    print("Verified",profile,len(files),"images and first-row CPU to guest parity")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode",choices=["prepare","sweep","verify","pressure"])
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("profile",choices=["standard","compact"],nargs="?",default="standard")
    args=parser.parse_args()
    p=Project(args.package,args.out)
    if args.mode=="prepare":prepare(p)
    if args.mode=="pressure":
        prepare(p)
        pressure(p)
    if args.mode=="sweep":
        try:sweep(p,args.profile)
        finally:p.client("render.close")
    if args.mode=="verify":verify(p,args.profile)
