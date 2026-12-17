"""Prepare matching on/off scenes and profile recorded WebGPU observations.

From plugins/vfx, use a pinned SDK and a fresh output directory or the
existing module_events.py output for the same package. Follow this order.

    python3 -B tests/event_views.py prepare PACKAGE OUT
    node tests/event_views.mjs OUT standard
    python3 -B tests/event_views.py standard PACKAGE OUT
    node tests/event_views.mjs OUT compact
    python3 -B tests/event_views.py compact PACKAGE OUT

Each profile stores the RGB comparison, PNGs, query batches and decoded
counters. The control export and its observations are under OUT/event-off.
"""
import argparse
import base64
import hashlib
import json
import struct
from pathlib import Path
from adaptive import observe
from project import Project, key, with_libraries, write


def read(path):
    return json.loads(path.read_bytes())


def compare_exports(out):
    """Prove that a single scalar in the sealed inputs controls this A/B."""
    paths=[]
    configs=[]
    builds=[]
    worlds=[]
    for folder in (out,out/"event-off"):
        auth=read(folder/"author.json")
        builds.append(auth["build"])
        app=Path(auth["export"])/auth["client"]
        paths.append(app)
        world=read(app/"world.json")
        payload=world["game"]["play"]["pluginInputs"]["vfx"]
        configs.append(base64.b64decode(payload.pop("data"),validate=True))
        payload.pop("digest")
        worlds.append(world)
    assert worlds[0]==worlds[1]
    identical={}
    for relative in ("orders.psbc","player.js","player_bg.wasm","scenery.json","scenery/foundation.mesh"):
        hashes=[hashlib.sha256((app/relative).read_bytes()).hexdigest() for app in paths]
        assert hashes[0]==hashes[1],relative
        identical[relative]=hashes[0]
    on,off=configs
    assert len(on)==len(off) and len(on)%4==0
    changes=[i for i in range(0,len(on),4) if on[i:i+4]!=off[i:i+4]]
    assert len(changes)==1
    offset=changes[0]
    thresholds=[struct.unpack_from("<f",data,offset)[0] for data in configs]
    assert thresholds==[.5,1.]
    write(out/"event-control.json",dict(builds=builds,identicalSha256=identical,
        configBytes=len(on),changedWordByteOffsets=changes,thresholds=thresholds))


def prepare(p, enabled):
    # The falling edge requires heat > threshold. Its declared maximum is 1,
    # so a threshold of 1 disables just this edge, including on the first step.
    source=read(p.package/"presets/cooling-sparks.json")
    event=source["emitters"][0]["events"][0]
    assert event["crossing"]=="falling" and event["threshold"]==.5
    assert source["modules"][0]["attributes"]["heat"]["max"]==1
    if not enabled:
        event["threshold"]=1
    args=dict(effect=source)
    response=p.cook("inspect",dict(args,events=1))["report"]
    if not (p.out/"scene.json").exists():
        example=p.package/"examples/module-events.psy"
        author=with_libraries(example)
        marker='{preset:"cooling-sparks"}'
        assert author.count(marker)==1
        scene=p.client("script.run",source=author.replace(marker,"{effect:ctx.input.effect}"),
            input=dict(effect=source,gameplay=example.with_suffix(".game.psy").read_text()),
            requestKey=key())["result"]
        p.rev=scene["revision"]
        write(p.out/"scene.json",scene)
    scene=read(p.out/"scene.json")
    assert scene["digest"]==response["digest"] and scene["revision"]==p.rev
    if not (p.out/"native.json").exists():
        observe(p,"module-events",(1,16,17,18,19,20,21,22,23))
    auth=read(p.out/"author.json")
    assert auth["release"]==p.release and scene["revision"]==auth["revision"]
    history=read(p.out/"native.json")["history"]
    assert [h["groups"] for h in history]==([1,1,0,0,0,0] if enabled else [0]*6)
    assert [h["live"] for h in history]==([0,0,2,2,2,0] if enabled else [0]*6)
    write(p.out/"event-view.json",dict(enabled=enabled,effect=source,query=response["query"],
        keys=[e["key"] for e in response["emitters"]],event=scene["event"]))
    print("Prepared",auth["build"],"threshold",event["threshold"])


def profile(p, mode, label):
    inputs=read(p.out/"event-view.json")
    raw=read(p.out/f"event-{mode}-frames.json")
    assert raw["profile"]==mode and raw["release"]==p.release
    assert raw["build"]==read(p.out/"author.json")["build"]
    diagnostics=[]
    for row in raw["frames"]:
        seen=row["observation"]
        args=dict(effect=inputs["effect"],observation=seen,requestedTick=seen["tick"])
        report=p.cook("profile",args)["report"]["diagnostics"]
        assert report["exact"] and report["frame"]==seen["frame"]
        counts=report["counters"]
        live=report["observed"]
        event=live["events"][0]["value"]
        assert live["samples"]==3 and live["queryFuel"]>0 and event["version"]==1
        assert counts["total"]["unsupported"]==0
        for name in ("embers","sparks"):
            assert live["emitters"][name]["live"]==counts["emitters"][name]["live"]
        assert report["graph"]["passes"]
        diagnostics.append(dict(label=row["label"],diagnostics=report))
    write(p.out/f"event-{mode}-diagnostics.json",diagnostics)
    print(mode,label,len(diagnostics),"matched guest and GPU observations")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command",choices=["prepare","standard","compact"])
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("engine",type=Path,nargs="?")
    args=parser.parse_args()
    for label,path in [("on",args.out),("off",args.out/"event-off")]:
        project=Project(args.package,path,args.engine)
        if args.command=="prepare":
            prepare(project,label=="on")
        else:
            profile(project,args.command,label)
    if args.command=="prepare":
        compare_exports(args.out)
