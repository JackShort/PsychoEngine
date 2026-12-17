"""Rehearse a reversible edit and a sounding game, through public calls only."""
import argparse
import subprocess
from agent import *


def pack(p):
    c=p.call
    tested=c("plugin.package.test", revision=p.rev, id="audio", examples=True)
    assert tested["ok"], tested
    about=p.cook("describe",{},[])["report"]
    assert about["dsp"]==read(p.package/"dsp.json")
    assert len(about["operators"])==22 and "repairClicks" in about["operators"]
    return dict(engineSha256=fingerprint(c.binary),package=p.sha,
                examples=tested["examples"],operators=about["operators"])


def loop(p,summary):
    c=p.call
    checks=read(PLUGIN/"tests/evidence.json")["nativeWasm"]
    raw=tone(rich=True)
    take=p.add("take",raw)
    before=c("asset.inspect",id="take")["asset"]
    args=read(p.package/"examples/loop.json")
    plan=p.cook("validate",args,[take])
    assert not plan["files"] and not plan["report"]["rendered"]
    first=p.cook("edit",args,[take])
    r=first["report"]
    assert r["plan"]==plan["report"]["plan"]
    for k,item in first["files"].items():
        assert item["metadata"]["sha256"]==checks["loop"]["products"][k]
    assert r["before"]["seam"]["residual"]>100*r["after"]["seam"]["residual"]
    doc=p.apply("circle",first)
    assert doc["assets"]=={"take":before["digest"]}
    assert r["sources"]["take"]["sha256"]==digest(raw)
    reject("stale authoring",c,"plugin.bake",id="audio",base=p.rev,
           invocation=first["invocation"]["id"],product="result",artifact=first["files"]["result"]["id"],
           asset="bad",author="Audio test",license="Original test signal",requestKey=key())
    print("original secure",flush=True)
    replay_files=[take,dict(id="recipe",document="circle",sha256=doc["digest"])]
    negative_tests=[
        ("cyclic",dict(revision="cycle",steps=[dict(op="reverse",id="a",input="a")]),[take]),
        ("invalid half-open",dict(revision="crop",steps=[dict(op="trim",id="a",input="take",start=10,end=49000)]),[take]),
        ("input digest mismatch",args,[dict(take,sha256="0"*64)]),
        ("missing",dict(revision="bad",output="absent"),replay_files),
        ("recipe work budget",dict(revision="over",steps=[
            dict(op="synth",id="bad",frames=2880000,voices=[dict(wave="sine",hz=220)]*5)]),[])]
    for reason,settings,files in negative_tests:
        reject(reason,c,"plugin.cook",revision=p.rev,id="audio",method="edit",
               sha256=p.sha,args=settings,files=files,requestKey=key())
    assert c("session.attach")["revision"]==p.rev
    assert c("plugin.documents",document="circle")["rows"][0]==doc
    print("preflight denials",flush=True)

    variant=p.cook("edit",dict(revision="circle-v2",name="high",append=[
        dict(id="raised",op="pitch",input="looped",semitones=5)]),replay_files)
    assert variant["report"]["after"]["frames"]==r["after"]["frames"]
    assert variant["report"]["parentHash"]==doc["digest"]
    assert variant["files"]["result"]["metadata"]["sha256"]!=checks["loop"]["products"]["result"]
    reject("previous document digest",c,"plugin.apply",id="audio",base=p.rev,document="circle",
           invocation=variant["invocation"]["id"],source=variant["files"]["source"]["id"],
           expected="0"*64,requestKey=key())
    high=p.apply("variation",variant)
    original=c("plugin.documents",document="circle")["rows"][0]
    assert original==doc and high["value"]["parent"]==doc["value"]["revision"]
    files=[take,dict(id="recipe",document="variation",sha256=high["digest"])]
    undo=p.cook("edit",dict(revision="undo",output="looped"),files)
    assert undo["files"]["result"]["metadata"]["sha256"]==checks["loop"]["products"]["result"]
    returned=p.apply("variation",undo,expected=high["digest"])
    files=[take,dict(id="recipe",document="variation",sha256=returned["digest"])]
    redo=p.cook("edit",dict(revision="redo",output="raised"),files)
    assert redo["files"]["result"]["metadata"]["sha256"]==variant["files"]["result"]["metadata"]["sha256"]
    print("branch, undo and reapply",flush=True)
    again=p.cook("edit",{},replay_files)
    assert again["report"]==r and again["files"]["result"]["metadata"]["sha256"]==checks["loop"]["products"]["result"]
    reject("new asset ID",c,"plugin.bake",id="audio",base=p.rev,product="result",asset="take",
           artifact=again["files"]["result"]["id"],invocation=again["invocation"]["id"],
           license="Test signal",author="Audio test",requestKey=key())
    p.bake("repaired",again)
    baked=c("asset.inspect",id="repaired")["asset"]
    assert baked["settings"]["derived"]["sha256"]==checks["loop"]["products"]["result"]
    assert c("asset.inspect",id="take")["asset"]==before
    assert (p.root / "assets/take.wav").read_bytes()==raw
    summary["loop"]=dict(hash=doc["digest"],sha256=take["sha256"],cost=first["cost"],
                         before=r["before"]["seam"],after=r["after"]["seam"],
                         frames=r["after"]["frames"],sourceUnchanged=True,bakeSha256=baked["settings"]["derived"]["sha256"],
                         undoExact=True,redoExact=True,denials=len(negative_tests)+3)
    print("document and asset preserved",flush=True)

def generated(p,summary):
    source=read(p.package/"examples/chord.json")
    piece=p.cook("edit",source,[])
    report=piece["report"]
    assert report["after"]["frames"]==84000 and report["after"]["clippedSamples"]==0
    for k,item in piece["files"].items():
        assert item["metadata"]["sha256"]==read(PLUGIN/"tests/evidence.json")["nativeWasm"]["chord"]["products"][k]
    for k,ext in [("result","wav"),("waveform","png"),("spectrogram","png")]:
        (p.out/("chord-"+k+"."+ext)).write_bytes(artifact(p.call,piece["files"][k]))
    doc=p.apply("instrument",piece)
    replay=p.cook("edit",{},[dict(id="recipe",document="instrument",sha256=doc["digest"])])
    assert replay["report"]==report
    p.bake("generated",replay)
    combo=[dict(id="take",asset="take"),dict(id="generated",asset="generated"),
           dict(id="recipe",document="circle")]
    reject("additional input",p.call,"plugin.cook",revision=p.rev,id="audio",method="edit",
           sha256=p.sha,args={},files=combo,requestKey=key())
    extra=p.cook("edit",dict(revision="ensemble-v1",images=False,
         sources=dict(generated=dict(origin="generated")),append=[
            dict(id="blend",op="layer",layers=[
                dict(input="looped",gainDb=-3),dict(input="generated",gainDb=-6,at=750)])]),combo)
    assert extra["report"]["after"]["frames"]==84750
    assert extra["report"]["after"]["markers"][0]["frame"]==750
    combined=p.cook("analyze",dict(compare="before", output="after"),
                    [dict(id="before",asset="take"),dict(id="after",asset="repaired")])
    assert combined["report"]["after"]["loops"][0]["end"]==39360
    assert combined["report"]["after"]["seam"]==summary["loop"]["after"]
    summary["chord"]=dict(frames=84000,markers=report["after"]["markers"],cost=piece["cost"],
             sha256=piece["files"]["result"]["metadata"]["sha256"],loudness=report["after"]["loudness"])
    print("source-free synth and wave analysis",flush=True)


def synthesizer(p,summary,client):
    from audio import read_wave
    c=p.call
    config=read(p.package/"examples/glass.json")
    config["graphs"]["wind"]=dict(continuous=True,nodes=[
        dict(id="buzz",type="plugin",plugin="audio",node="reed"),
        dict(id="air",type="plugin",plugin="audio",node="air"),
        dict(id="pair",type="mix",inputs=["buzz","air"]),
        dict(id="out",type="plugin",plugin="audio",node="tremolo",
             inputs={"dry":"pair"},controls={"speed":3.5,"depth":0.25})])
    script=(p.package/"examples/play.psy").read_text()
    p.rev=c("scene.patch",base=p.rev,requestKey=key(),ops=[
        dict(op="game.set",field="play.audio",value=config),
        dict(op="game.set",field="play.sdk",value=dict(version=1,actorView="none")),
        dict(op="script.set",id="game",source=script)])["revision"]
    linked=c("audio.inspect",bake=True)
    assert len(linked["graphs"])==2 and all(g["continuous"] for g in linked["graphs"])
    breeze=c("audio.render",revision=p.rev,mix=dict(samples=12000,events=[
        dict(sample=121,cue="wind",instance="sustain"),dict(sample=9800,stop="sustain")]),requestKey=key())
    assert breeze["report"]["peak"]>0.01 and not breeze["report"]["clipped"]
    run=c("run.start",revision=p.rev,requestKey=key())["run"]
    c("run.step",run=run,expectedTick=0,ticks=70,requestKey=key())
    actual=c("audio.render",run=run,requestKey=key())
    s=actual["report"]["continuous"]
    assert (s["starts"],s["stops"],s["edits"],s["dropped"],s["active"])==(1,1,2,0,[])
    assert actual["report"]["peak"]>0.05 and not actual["report"]["clipped"]
    wav=read_wave(c,actual)
    (p.out/"chime.wav").write_bytes(wav)
    resumed=c("audio.render",run=run,fromTick=30,requestKey=key())
    assert read_wave(c,resumed)[44:]==wav[44+30*800*4:]
    ref=p.out/"stream.json"
    save(ref,dict(config=config,library=read(p.package/"dsp.json"),
         samples=actual["report"]["samples"],expected=digest(wav[44:]),events=[
            dict(sample=831,cue="chime",instance="voice"),
            dict(sample=13674,parameter="brightness",value=0.8),
            dict(sample=28934,parameter="toneHz",value=330),
            dict(sample=48140,stop="voice")]))
    summary["stream"]=json.loads(subprocess.check_output(
        ["node",PLUGIN/"tests/stream.mjs",Path(client).resolve(),ref]))
    summary["stream"]["nativeSeekExact"]=True
    print("continuous PCM, block sizes and automation",flush=True)

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--out",type=Path,required=True)
    cli.add_argument("--engine",type=Path,default=ENGINE/"target/release/engine")
    cli.add_argument("--client",type=Path,default=ENGINE/"target/client")
    cli.add_argument("--package",type=Path,default=CACHE/"package")
    args=cli.parse_args()
    p=Project(args.out,package=args.package,binary=args.engine)
    summary=pack(p)
    loop(p,summary)
    generated(p,summary)
    synthesizer(p,summary,args.client)
    save(p.out/"report.json",summary)
    print("Verified",p.out/"report.json")

