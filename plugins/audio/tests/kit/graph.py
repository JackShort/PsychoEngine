#!/usr/bin/env python3
"""Rebind samples in a continuing game through public runtime.audition.
Use G18 --sdk/--package/--out or a development --engine and --client pair.
"""
import copy
import json
import math
import shutil
from pathlib import Path
import sys
import tempfile

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import g18
args = g18.parse()
if args.resume or args.stage:
    raise SystemExit("Choose a fresh output path, no phase selector")
from agent import *
import audition

review = PLUGIN/"tests/review"

def pin(p, name, data):
    row = p.add(name,data)
    return dict(asset=name,sha256=row["sha256"])

def config():
    # Two graph cues share a file. A temporary replacement must reach
    # only the graph under review. A second clip remains bound by manifest.
    return dict(reverb=0,graphs={
        "pad":dict(continuous=True,bus="effects",gain=1,fade=0,nodes=[
            dict(id="main",type="sample",file="recorded",loop=True)]),
        "hit":dict(duration=.24,bus="dialogue",gain=.55,fade=0,nodes=[
            dict(id="main",type="sample",file="recorded",end=9000),
            dict(id="base",type="sample",file="bed"),
            dict(id="both",type="mix",inputs=["main","base"])])})

def peak_span(data, offset, rate):
    peaks=[]
    for j in range(-16,0):
        a=offset+round(rate*.005*j)
        b=offset+round(rate*.005*(j+1))
        peaks.append(max(map(abs,data[a:b])))
    return 20*math.log10(max(peaks)/min(peaks))

def components(data, start, rate):
    a=start+round(rate*.03)
    x=data[a:a+round(rate*.15)]
    def level(f):
        w=math.tau*f/rate
        return 2*math.hypot(sum(t*math.sin(i*w) for i,t in enumerate(x)),
                            sum(t*math.cos(i*w) for i,t in enumerate(x)))/len(x)
    return dict(replacement440=level(440),bed660=level(660),alternative880=level(880))

def unchanged(c,tap):
    assert not c("runtime.audio",attachment=tap.watch).get("preview")

def test(p):
    c=p.call
    home(p,args.client)
    # Optional for slow debug encoders. The engine verifies its entire
    # player transfer cache byte for byte before accepting a cache hit.
    cache=os.environ.get("AUDIO_TEST_PLAYER_CACHE")
    if cache:
        dst=p.out/"state/transfer-cache"
        dst.mkdir(mode=0o700,exist_ok=True)
        shutil.copyfile(cache,dst/"player.bin")
    src=pin(p,"recorded",(review/"host188/edit-result.wav").read_bytes())
    originalBed=pin(p,"bed",tone(14400,hz=660))
    build,base=audition.build(p,config(),export=True)
    beforeRevision=p.rev
    main=read(base/"manifest.json")
    files=main["files"]
    assert files["player_bg.wasm"]["sha256"]==g18.sha(args.client/"player_bg.wasm")
    assert files["audio-graphs.mjs"]["sha256"]==g18.sha(HOME/"web/audio-graphs.mjs")
    assert all("audio-page" not in k for k in files)
    assert not any(b"__developmentAudio" in f.read_bytes() for f in base.rglob("*.mjs"))
    with audition.player(p,build) as tap:
        start=round(.04*tap.rate)
        def held(tag):
            return tap.read(tag,["effects"],round(1.3*tap.rate),
                [dict(cue="pad",instance="clip",offset=start),dict(stop="clip",offset=round(1.23*tap.rate))])
        def finite(tag):
            return tap.read(tag,["dialogue"],round(.53*tap.rate),[dict(cue="hit",offset=start)])
        a,left,x=held("before")
        f0,first,fx=finite("finiteBefore")
        # These assets did not exist when the game was authored and launched.
        edit=pin(p,"looped",(review/"loops/selected-result.wav").read_bytes())
        alt=pin(p,"single",tone(13230,rate=44100,hz=440,channels=1))
        second=pin(p,"alternate",tone(14400,hz=880))
        short=pin(p,"tiny",tone(4096))
        assert beforeRevision!=p.rev and edit["sha256"]==read(review/"loops/report.json")["audition"]["review"]["resultSha256"]
        names=("looped","single","alternate","tiny")
        assert not any(f"audio/{n}.wav" in files for n in names)
        params=dict(attachment=tap.handle,action="preview",cue="pad",graph="pad",
                    revision=p.rev,sampleBindings={"recorded":edit})
        refused=[]
        def denied(reason, **changes):
            query=dict(params,**changes)
            reject(reason,c,"runtime.audition",requestKey=key(),**query)
            refused.append(reason)
        denied("runtime_read_only",attachment=tap.watch)
        denied("graph does not read",sampleBindings={"bed":edit})
        denied("sampleBindings must map",sampleBindings={})
        denied("invalid sampleBindings",sampleBindings={"recorded":dict(asset="looped")})
        denied("invalid sampleBindings",sampleBindings={"recorded":dict(edit,extra="bad")})
        denied("sample recorded checksum mismatch",sampleBindings={"recorded":dict(edit,sha256="0"*64)})
        denied("missing WAV asset",revision=beforeRevision)
        denied("preview checksum mismatch",sha256="0"*64)
        denied("requires a graph preview",action="play")
        denied("source frames",cue="hit",graph="hit",sampleBindings={"recorded":short})
        unchanged(c,tap)
        # A second controller must not clear this attachment's active edit.
        other=tap.command("attach",instance=tap.scene["instance"],access="control")["attachment"]
        preview=tap.command("audition",**params)["preview"]
        tok=preview["preview"]
        try:
            assert preview["sampleBindings"]["recorded"]["sha256"]==edit["sha256"]
            assert preview["samples"]["ready"] and preview["samples"]["files"]["recorded"]["frames"]==48000
            reject("does not own",c,"runtime.audition",attachment=other,preview=tok,
                   action="restore",requestKey=key())
            reject("ID has changed",c,"runtime.audition",attachment=tap.handle,preview="bogus",
                   action="restore",requestKey=key())
            denied("Restore the active audition")
            b,right,y=held("selected")
            assert b["preview"]["preview"]==tok
            _,isolated,_=finite("isolatedSibling")
            assert isolated==first
        finally:
            tap.command("audition",attachment=tap.handle,action="restore",preview=tok)
        unchanged(c,tap)
        a2,restored,z=held("restored")
        span=[peak_span(t,start+tap.rate,tap.rate) for t in (x,y,z)]
        assert span[0]>2.75 and span[1]<.08 and abs(span[0]-span[2])<.005,span
        assert left!=right and max(abs(u-v) for u,v in zip(x,z))<5e-5
        assert a["listener"]==b["listener"]==a2["listener"]
        # Reuse the hash of the entire graph + binding packet.
        replay=tap.command("audition",**params,sha256=preview["sha256"])["preview"]
        tap.command("audition",attachment=tap.handle,action="restore",preview=replay["preview"])
        assert replay["sha256"]==preview["sha256"] and replay["preview"]!=tok
        finiteArgs=dict(params,cue="hit",graph="hit",sampleBindings={"recorded":alt})
        one=tap.command("audition",**finiteArgs)["preview"]
        try:
            assert one["samples"]["files"]["recorded"]["sourceRate"]==44100
            assert one["samples"]["files"]["recorded"]["channels"]==1
            assert one["samples"]["files"]["bed"]["sourceRate"]==48000
            _,_,fy=finite("finiteOne")
        finally:
            tap.command("audition",attachment=tap.handle,action="restore",preview=one["preview"])
        both=tap.command("audition",**dict(finiteArgs,sampleBindings={"recorded":alt,"bed":second}))["preview"]
        try:
            _,_,fz=finite("finiteBoth")
        finally:
            tap.command("audition",attachment=tap.handle,action="restore",preview=both["preview"])
        depth=[components(row,start,tap.rate) for row in (fx,fy,fz)]
        assert depth[0]["replacement440"]<.005
        assert depth[1]["replacement440"]>.04 and depth[1]["bed660"]>.04,depth
        assert depth[2]["replacement440"]>.04 and depth[2]["bed660"]<.005
        assert depth[2]["alternative880"]>.04,depth
        assert first==finite("finiteRestored")[1]
        # The same operation must be usable from ordinary authoring code.
        kit=ENGINE/"examples/programs/audio-graph-ab.psy"
        ab=c("script.run",source=kit.read_text(),requestKey=key(),input={
            k:finiteArgs[k] for k in ("cue","graph","attachment","sampleBindings")
        } | dict(events=[dict(cue="hit",offset=start)],frames=round(.53*tap.rate),
                 buses=["dialogue"]))["result"]
        assert ab["complete"] and ab["listenerMatched"] and ab["changed"] and ab["exactRestore"],ab
        assert ab["preview"]["sha256"]==one["sha256"]
        assert ab["before"]["wav"]["sha256"]==digest(first)
        unchanged(c,tap)
        # Try a newer graph revision whose logical file ID was never shipped.
        revised=copy.deepcopy(config()["graphs"]["pad"])
        revised["nodes"][0]["file"]="looped"
        p.rev=c("audio.set",base=p.rev,id="revised",value=revised,requestKey=key())["revision"]
        fresh=dict(attachment=other,action="preview",cue="pad",graph="revised",revision=p.rev)
        reject("absent from live build",c,"runtime.audition",**fresh,requestKey=key())
        late=tap.command("audition",**fresh,sampleBindings={"looped":edit})["preview"]
        assert late["graph"]=="revised" and late["revision"]==p.rev
        assert tap.command("detach",attachment=other)["detached"]
        unchanged(c,tap)
        assert c("session.attach")["revision"]==p.rev
        assert c("build.verify",build=build)["verified"]>8
        assert read(base/"manifest.json")==main
        for tag in ("before","selected","restored"):
            for suffix in ("wav","png"):
                f=tag+"."+suffix
                (args.out/f).write_bytes((p.out/f).read_bytes())
        return dict(package=p.sha,base=beforeRevision,revision=p.rev,sources=[src,originalBed],
                    preview=preview,finite=[one,both],newGraph=late,detached=True,refused=refused,
                    period=tap.rate,peakSpanDb=span,frequencyComponents=depth,exactRestore=left==restored,
                    maxRestoreError=max(abs(u-v) for u,v in zip(x,z)),finiteExactRestore=True,
                    unchangedSibling=True,wrongOwnerDenied=True,pinnedPacketReplay=True,
                    manifestUnchanged=True,capture=tap.report,
                    authoringKit=dict(program=g18.sha(kit),**{k:ab[k] for k in
                        ("complete","listenerMatched","changed","exactRestore","runningRevision",
                         "previewRevision")}))

if __name__=="__main__":
    args.out.mkdir(parents=True)
    stamps=g18.fingerprint(args)
    with tempfile.TemporaryDirectory(dir=args.out) as d:
        p=Project(Path(d),package=args.package,binary=args.engine)
        report=test(p)
        report.update(host=stamps["engine"],player=stamps["player"],sdk=stamps.get("sdk"),
                      graph=stamps["resourceFiles"]["web/audio-graphs.mjs"],
                      harness=stamps["resourceFiles"]["tools/live/audio-page.mjs"])
        save(args.out/"report.json",report)
        print("Passed",report["peakSpanDb"],report["exactRestore"],flush=True)

