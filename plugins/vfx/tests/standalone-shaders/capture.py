"""Collect WGSL and corresponding public previewBirth and plugin.run rows."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import sys


def save(path, value):
    path.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n")


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def guest_body(row):
    # These recipes have no appearance overrides. 'size' and 'tint'
    # therefore also compare against the public committed values.
    return dict(position=row["position"], previous=row["previous"], velocity=row["velocity"],
                age=row["age"], life=row["life"], size=row["width"], rotation=row["rotation"],
                tint=row["tint"], lanes=row["attributes"])


def capture(project, topic, key, inputs, variants):
    p=project
    folder=p.out
    guide=p.cook("describe",dict(topic=topic))["report"]["details"]["source"]
    (folder/"recipe.psy").write_text(guide)
    d=p.client("script.run",source=guide,input=inputs,requestKey=key())["result"]
    effect=d["effect"]
    plan=p.cook("create",dict(effect=effect),save="created")
    report=plan["report"]
    assert report["digest"]==d["digest"] and d["revision"]==p.rev
    p.bind(plan)
    seed=d["trace"]["seed"]
    groups=[]
    for emitter in report["emitters"]:
        desc=emitter.get("spawnPrograms")
        if not desc: continue
        assert len(desc["steps"])==1
        module=next(m for m in report["modules"] if m["id"]==desc["steps"][0]["module"])
        assert module["stage"] in ["particleSpawn","particleEvent"]
        text=module["wgslTypes"]+"\n"+module["wgsl"]
        path=folder/(module["function"]+".wgsl")
        path.write_text(text)
        defaults=[[0,0,0,0] for _ in range(16)]
        for param in report["parameters"]: defaults[param["slot"]]=param["default"]
        groups.append(dict(emitter=emitter["id"],emitterKey=emitter["key"],
            name=module["function"],stage=module["stage"],sha256=sha(text),
            wgsl=text,defaults=defaults,source=d["digest"],rows=[]))
    assert groups
    for j,params in enumerate(variants):
        sheet=p.cook("sheet",dict(effect=effect,expected=d["digest"],seed=seed,params=params))
        launch=sheet["report"]["preview"]["series"][0]["state"]["launch"]
        calls=[dict(tick=1,method="playSet",args=launch)]
        # Queries see the last committed tick. Read each child on its
        # exact birth tick and capture the group before its delivery.
        if topic=="impact":
            event_tick=d["measurement"]["events"]["samples"][0]["emittedTick"]
            calls.append(dict(tick=event_tick+1,method="queuedEvent",args=dict(index=0)))
            for i in range(8):
                calls.append(dict(tick=event_tick+2,method="particle",
                                  args=dict(emitter=groups[0]["emitterKey"],index=i)))
        else:
            # Each rosette emitter produces two particles per tick. Sample
            # before expiry so local pool index still equals birth ordinal.
            for i in [0,1,6,7,22,23,58,59,118,119,122,123]:
                for g in groups:
                    calls.append(dict(tick=i//2+2,method="particle",
                                      args=dict(emitter=g["emitterKey"],index=i)))
        case=dict(ticks=calls[-1]["tick"],calls=calls)
        result=p.client("plugin.run",id="vfx",case=case)["report"]
        save(folder/f"trial-{j}.json",dict(params=params,case=case,report=result))
        assert len(result["methods"])==len(calls)
        queued=None
        for entry,call in zip(result["methods"],calls):
            value=entry["result"]
            assert entry["method"]==call["method"] and value["status"]==1
            if call["method"]=="queuedEvent":
                assert value["tick"]==value["emittedTick"] and value["groups"]==1
                queued=value
            if call["method"]!="particle": continue
            g=next(g for g in groups if g["emitterKey"]==call["args"]["emitter"])
            assert value["born"]==value["tick"]==call["tick"]-1
            assert value["ordinal"]==call["args"]["index"]
            args=dict(effect=effect,expected=d["digest"],seed=seed,emitter=g["emitter"],
                      ordinal=value["ordinal"],params=params)
            if queued:
                assert value["parent"]==queued["parent"] and queued["target"]==g["emitterKey"]
                args.update(event=queued,eventIndex=value["ordinal"])
            preview=p.cook("previewBirth",args)["report"]
            assert preview["digest"]==d["digest"]
            birth=preview["birthSample"]
            trace=birth["trace"][0]
            assert len(birth["trace"])==1 and ("eventData" in birth)==(g["stage"]=="particleEvent")
            guest=guest_body(value)
            # The shader implements one module. Origin/previous are reset
            # only by the surrounding birth scheduler, after the last call.
            for field,v in guest.items():
                expected=trace["after"]["position" if field=="previous" else field]
                assert expected==birth["result"][field]==v,(field,expected,v)
            assert value["origin"]==value["position"]==value["previous"]
            g["rows"].append(dict(variant=j,tick=value["tick"],ordinal=value["ordinal"],
                seed=seed,dt=birth["dt"],before=trace["before"],after=trace["after"],
                random=trace["birthRandom"],params=birth["parameterSlots"],
                eventData=birth.get("eventData"),guest=guest))
    for g in groups:
        print(topic,g["name"],g["stage"],len(g["rows"]),"matched guest and inspector",flush=True)
    return groups


def update(p):
    """The preset's only parent update writes heat and size before integration."""
    args=dict(preset="cooling-sparks")
    made=p.cook("create",args,save="created")
    report=made["report"]
    p.bind(made)
    module=next(m for m in report["modules"] if m["id"]=="cool")
    assert module["stage"]=="particleUpdate" and module["writes"]==["heat","size"]
    text=module["wgslTypes"]+"\n"+module["wgsl"]
    (p.out/(module["function"]+".wgsl")).write_text(text)
    defaults=[[0,0,0,0] for _ in range(16)]
    param,=report["parameters"]
    assert param["id"]=="cooling"
    defaults[param["slot"]]=param["default"]
    parent=report["emitters"][0]
    rows=[]
    for j,params in enumerate([{},dict(cooling=3.75)]):
        settings=dict(**args,expected=report["digest"],params=params,seed=31)
        launch=p.cook("sheet",settings)["report"]["preview"]["series"][0]["state"]["launch"]
        measured=p.cook("report",dict(**settings,seconds=.4),save=f"inspector-{j}")["report"]
        event=measured["measurement"]["moduleEvents"]["samples"][0]
        t=event["emittedTick"]
        child=dict(emitter=parent["key"],index=0)
        calls=[dict(tick=1,method="playSet",args=launch),
               dict(tick=t,method="particle",args=child),
               dict(tick=t+1,method="particle",args=child),
               dict(tick=t+1,method="queuedEvent",args=dict(index=0))]
        case=dict(ticks=t+1,calls=calls)
        result=p.client("plugin.run",id="vfx",case=case)["report"]
        save(p.out/f"trial-{j}.json",dict(params=params,case=case,report=result))
        start,old,now,queue=[entry["result"] for entry in result["methods"]]
        assert start["status"]==old["status"]==now["status"]==queue["status"]==1
        assert old["id"]==now["id"]==event["parent"] and now["tick"]==t==old["tick"]+1
        assert all(queue[k]==value for k,value in event.items())
        assert now["attributes"]==event["attributes"] and now["position"]==event["position"]
        # The scheduler copies position to previous and sets age before
        # executing this module. The module itself reads only heat and dt.
        dt=struct.unpack("<f",struct.pack("<f",1/60))[0]
        before=guest_body(old)
        before.update(previous=old["position"],age=now["age"])
        slots=[list(defaults[0])]
        if params: slots[param["slot"]][0]=params["cooling"]
        rows.append(dict(variant=j,tick=t,ordinal=now["ordinal"],seed=31,dt=dt,before=before,
            random=[0,0,0,0],params=slots,eventData=None,guest=guest_body(now),
            after=dict(lanes=event["attributes"],velocity=event["velocity"],tint=event["tint"])))
    print(module["name"] if "name" in module else module["function"],"thresholds",[row["tick"] for row in rows])
    return dict(emitter=parent["id"],emitterKey=parent["key"],name=module["function"],
                stage=module["stage"],sha256=sha(text),wgsl=text,defaults=defaults,
                source=report["digest"],rows=rows)


def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("package",type=Path)
    ap.add_argument("out",type=Path)
    ap.add_argument("--helpers",type=Path,default=Path("plugins/vfx/tests"))
    args=ap.parse_args()
    sys.path.insert(0,str(args.helpers.resolve()))
    from project import Project,key
    args.out.mkdir(parents=True,exist_ok=True)
    bundle=dict(version=1,absoluteTolerance=1e-5,groups=[])
    # Extra row set reads all six event rows, including the parent ID,
    # event time and group ordinal unused by the default fan function.
    clocks="""function fan(p,inputs,dt){
      const impact=p.eventTick+p.eventOrdinal+p.eventKind
      const h=p.eventParent/16777216
      const s=inputs.spread*(p.eventIndex+1)/p.eventCount
      return {position:p.eventPosition+p.eventNormal*s,
        velocity:p.eventVelocity*0.5,tint:p.eventTint*h,impact}
    }"""
    for folder,topic,inputs,variants in [
        ("spawn","birth",{},[{},dict(radius=.46)]),
        ("event","impact",{},[{},dict(spread=.14)]),
        ("clocks","impact",dict(source=clocks),[{}])]:
        p=Project(args.package,args.out/folder)
        if "release" in bundle: assert p.release==bundle["release"]
        bundle.update(release=p.release,**p.sdk)
        bundle["groups"].extend(capture(p,topic,key,inputs,variants))
    p=Project(args.package,args.out/"update")
    assert p.release==bundle["release"]
    bundle["groups"].append(update(p))
    save(args.out/"exports.json",bundle)


if __name__=="__main__": main()
