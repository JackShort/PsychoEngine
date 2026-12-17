"""Reproduce sample-accurate click localization, repair and live restoration on an installed package."""
import argparse
import io
import os
from pathlib import Path
import struct
import time
import wave

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--sdk",type=Path,required=True)
    cli.add_argument("--package",type=Path,required=True)
    cli.add_argument("--out",type=Path,required=True)
    cli.add_argument("--browser",action="store_true",help="Run in the already prepared project")
    args=cli.parse_args()
    args.sdk=args.sdk.resolve()
    args.out=args.out.resolve()
    args.package=args.package.resolve()
    if not __debug__ or not (args.sdk/"sdk.json").is_file():
        cli.error("Enable assertions and use a sealed SDK")
    if args.out.is_relative_to(args.package) or args.out.is_relative_to(args.sdk):
        cli.error("Keep test results outside the package and SDK")
    if not args.browser and args.out.exists():
        cli.error("Choose a fresh test directory")
    os.environ["AUDIO_TEST_HOME"]=str(args.sdk)

from agent import HOME, Project, artifact, digest, fingerprint, key, read, reject, save
from parity import recording, compare_repair, png
from audio import UI
from author import await_build
from tap import player

GAME="""
return {step(f){
  if(f.tick===1)f.sound("held",{instance:"held"})
  const repeat=f.pressed.ring||f.state.repeat||false
  if(repeat&&f.tick%29===0)f.sound("probe")
  return {state:{repeat}}
}}
"""

def run(p, mode, **opts):
    payload=dict(mode=mode,sha256=p.sha,**opts)
    if mode!="listen":
        payload["asset"]="crackle"
    res=p.call("script.run",source=(p.package/"examples/clicks.psy").read_text(),input=payload,
               requestKey=key(),timeoutMs=60000)
    print(mode,res["calls"],flush=True)
    return res["result"]

def commit(plan):
    return dict(document="repairdoc",asset="repair",author="Audio package test",
                license="Original synthetic signal",distribute=False,
                recipeSha256=plan["recipeSha256"],resultSha256=plan["resultSha256"])

def refused(p,why,mode,**options):
    try:
        run(p,mode,**options)
    except RuntimeError as exc:
        assert why in str(exc),str(exc)[:400]
    else:
        raise AssertionError("expected rejection for "+why)
    assert p.call("session.attach")["revision"]==p.rev

def prepare(p):
    c=p.call
    clean,damaged=recording()
    pin=p.add("crackle",damaged)
    for name,data in [("reference",clean),("source",damaged)]:
        (p.out/(name+".wav")).write_bytes(data)
    config=dict(reverb=0,cues={"probe":dict(bus="effects",file="crackle",pitch=1,gain=.8)},
                graphs={"held":dict(continuous=True,bus="ambient",nodes=[
                    dict(id="tone",type="oscillator",hz=110),
                    dict(id="quiet",type="gain",input="tone",gain=.03)])})
    ops=[dict(op="game.set",field="play.audio",value=config),
         dict(op="game.set",field="play.sdk",value=dict(version=1,actorView="none")),
         dict(op="game.set",field="play.controls",value=dict(move=False,actions=[dict(id="ring",key="KeyB")])),
         dict(op="terrain.configure",value={"form":"void","water":"dry"}),
         dict(op="game.set",field="environment.vegetation",value=0),
         dict(op="ui.set",source=UI),dict(op="script.set",id="game",source=GAME)]
    p.rev=c("scene.patch",base=p.rev,ops=ops,requestKey=key())["revision"]
    measured=run(p,"inspect")
    chosen=read(p.package/"examples/clicks.json")["steps"][0]["regions"]
    assert measured["clip"]["clicks"]["total"]==2
    assert [q["region"] for q in measured["clip"]["clicks"]["candidates"]]==chosen
    spec=dict(sourceSha256=pin["sha256"],regions=chosen)
    plan=run(p,"plan",**spec)
    fixed=artifact(c,plan["files"]["result"])
    differences=compare_repair(clean,damaged,fixed)
    assert not plan["after"]["clicks"]["total"]
    assert c("session.attach")["revision"]==p.rev
    refused(p,"Source pin changed","plan",regions=chosen,sourceSha256="0"*64)
    refused(p,"overlaps","plan",regions=chosen+chosen,sourceSha256=pin["sha256"])
    refused(p,"Review pins changed","save",commit=dict(commit(plan),resultSha256="0"*64),**spec)
    refused(p,"Review pins changed","save",commit=dict(commit(plan),recipeSha256="0"*64),**spec)
    assert not c("plugin.documents")["total"]
    job=await_build(c,c("build.create",revision=p.rev,requestKey=key()))
    assert job["state"]=="succeeded",job
    build=job["build"]
    assert c("build.verify",build=build)["verified"]>8
    report=dict(sdk=digest((HOME/"sdk.json").read_bytes()),engine=fingerprint(c.binary),package=p.sha,
                revision=p.rev,build=build,sourceSha256=pin["sha256"],referenceSha256=digest(clean),
                resultSha256=digest(fixed),recipeSha256=plan["recipeSha256"],regions=chosen,
                errors=differences,rejections=["source","overlap","result","recipe"])
    save(p.out/"prepared.json",report)
    print("prepared",build,p.sha,flush=True)

def matrix(p):
    """All eight gap widths, both channels and a slowly changing pitch."""
    from math import sin, cos, tau, sqrt
    raw=io.BytesIO()
    paired=[]
    with wave.open(raw,"wb") as w:
        w.setparams((2,2,48000,0,"NONE","not compressed"))
        for i in range(24000):
            t=i/48000
            env=.68-.32*cos(tau*t*2)
            x=.24*sin(tau*(198+t*1320)*t)+.09*sin(tau*676*t)
            y=.21*sin(tau*(1280-t*935)*t)+.1*sin(tau*395*t)
            paired.append([round(v*env*32768) for v in (x,y)])
            w.writeframesraw(struct.pack("<hh",*paired[-1]))
    clean=raw.getvalue()
    faulty=bytearray(clean)
    selected={}
    regions=[]
    for k in range(64):
        ch=k//8%2
        start=192+365*k
        end=start+1+k%8
        regions.append(dict(start=start,end=end,channel=["left","right"][ch]))
        sign=1 if (k//16+k)%2 else -1
        for i in range(start,end):
            linear=paired[start-1][ch]+(paired[end][ch]-paired[start-1][ch])*(i-start+1)/(end-start+1)
            selected[i,ch]=round(linear)-paired[i][ch]
            struct.pack_into("<h",faulty,44+i*4+2*ch,paired[i][ch]+sign*16000)
    original=p.add("cleanbed",clean)
    fault=p.add("noisybed",bytes(faulty))
    a=p.cook("analyze",dict(images=False,scanClicks=True),[original])
    assert a["report"]["after"]["clicks"]["total"]==0
    request=dict(revision="test",images=False,scanClicks=True,steps=[
        dict(id="patched",input="noisybed",op="repairClicks",regions=regions)])
    response=p.cook("edit",request,[fault])
    detected=response["report"]["before"]["clicks"]
    assert detected["total"]==64 and [x["region"] for x in detected["candidates"]]==regions,detected["total"]
    assert response["report"]["after"]["clicks"]["total"]==0
    repaired=artifact(p.call,response["files"]["result"])
    assert len(clean)==len(repaired)
    errors=[]
    for i,row in enumerate(struct.iter_unpack("<hh",repaired[44:])):
        for ch,value in enumerate(row):
            d=value-paired[i][ch]
            if (i,ch) in selected:
                errors.append(d)
            else:
                assert d==0
    def rms(seq):
        return sqrt(sum(x*x for x in seq)/len(seq))
    assert len(errors)==len(selected)==288
    receipt=dict(regions=len(regions),changed=len(errors),unchanged=len(paired)*2-len(errors),
                 linearRms=rms(selected.values()),repairedRms=rms(errors),peakError=max(map(abs,errors)),
                 unit="PCM16 codes",before=detected["total"],after=0,cost=response["cost"],
                 original=digest(clean),damaged=digest(faulty),repaired=digest(repaired))
    assert receipt["repairedRms"]<receipt["linearRms"]
    save(p.out/"matrix.json",receipt)
    print("matrix",receipt["linearRms"],receipt["repairedRms"],receipt["peakError"],flush=True)

def inspect_voice(p, tap):
    current=p.call("runtime.audio",attachment=tap.watch)
    assert current["available"] and current["instance"]==tap.scene["instance"] and not current.get("preview")
    assert current["revision"]==tap.scene["revision"] and current["build"]==tap.scene["build"]
    state=current["mixer"]["graphs"]["continuous"]["state"]
    assert (state["starts"],state["stops"],state["dropped"],len(state["active"]))==(1,0,0,1)
    voice=state["active"][0]
    assert voice["instance"]=="held"
    return dict(start=voice["start"],age=voice["age"],stamp=current["stamp"])

def examine(pair, count):
    assert pair["complete"] and not pair["missing"] and pair["clockBracketed"]
    assert pair["requested"]==pair["range"] and pair["frames"]==52800 and pair["sampleRate"]==48000
    assert pair["source"]=="live game mix" and pair["physicalOutput"]=="unmeasured"
    assert pair["buses"]==["effects"] and not any(pair["levels"]["atOrAboveFullScale"])
    assert pair["stamps"][0]["sample"]<=pair["range"][0] and pair["stamps"][1]["sample"]>=pair["range"][1]
    assert all(s["tick"] is not None and s["frame"] is not None for s in pair["stamps"])
    if count is not None:
        assert pair["clicks"]["total"]==count,pair["clicks"]
        assert len(pair["located"])==2
        for item in pair["located"]:
            assert item["heard"]==[bool(count)]*2,item

def fetch(p, item):
    return artifact(p.call,dict(item,metadata={"sha256":item["sha256"]}))

def pcm(raw):
    with wave.open(io.BytesIO(raw),"rb") as w:
        assert (w.getnchannels(),w.getsampwidth(),w.getframerate(),w.getnframes())==(2,2,48000,52800)
        return [n for (n,) in struct.iter_unpack("<h",w.readframes(52800))]

def live(p):
    c=p.call
    prep=read(p.out/"prepared.json")
    assert prep["sdk"]==digest((HOME/"sdk.json").read_bytes()) and prep["engine"]==fingerprint(c.binary)
    assert prep["package"]==p.sha
    candidate=p.out/"saved.json"
    if candidate.exists():
        assert p.rev==read(candidate)["revision"]
    else:
        assert p.rev==prep["revision"]
    interrupted=[]
    with player(p,prep["build"]) as t:
        t.scene["revision"]=prep["revision"]
        first=inspect_voice(p,t)
        assert t.rate==48000
        opts=dict(attachment=t.handle,cue="probe",bus="effects",repeats=2,sourceSha256=prep["sourceSha256"])
        def capture(mode,**kwargs):
            for i in range(3):
                result=run(p,mode,leadSamples=8192+i*37,**kwargs,**opts)
                if result["complete"]:
                    save(p.out/(mode+".json"),result)
                    assert result["instance"]==t.scene["instance"] and result["build"]==prep["build"]
                    assert result["liveRevision"]==prep["revision"]
                    return result
                interrupted.append(result)
                save(p.out/"interrupted.json",interrupted)
                time.sleep(1.2)
            raise AssertionError("no complete interval for "+mode)
        # Validate binding and source before allowing scheduled sounds.
        refused(p,"unity-rate","inspect",**dict(opts,bus="ambient"))
        measured=capture("inspect")
        examine(measured["before"],4)
        assert [r["region"] for r in measured["before"]["located"]]==prep["regions"]
        spec=dict(regions=prep["regions"],sourceSha256=prep["sourceSha256"])
        plan=run(p,"plan",**spec)
        assert all(plan[k]==prep[k] for k in ("resultSha256","recipeSha256"))
        fixed=artifact(c,plan["files"]["result"])
        (p.out/"repaired.wav").write_bytes(fixed)
        if not candidate.exists():
            saved=run(p,"save",commit=commit(plan),**spec)
            save(candidate,saved)
        else:
            saved=read(candidate)
        p.rev=saved["revision"]
        assert saved["candidateSha256"]==digest(fixed)
        assert c("session.attach")["revision"]==p.rev and saved["base"]==prep["revision"]
        doc=c("plugin.documents",document=saved["document"])["rows"][0]
        assert doc["digest"]==prep["recipeSha256"]
        assert c("asset.inspect",id="crackle",revision=p.rev,verify=True)["sha256"]==prep["sourceSha256"]
        new=c("asset.inspect",id="repair",revision=p.rev,verify=True)
        assert new["sha256"]==digest(fixed) and not new["asset"]["distribute"]
        candidate_pin=dict(candidate="repair",candidateSha256=digest(fixed))
        reject("runtime_read_only",c,"runtime.audition",attachment=t.watch,action="preview",cue="probe",
               revision=p.rev,asset="repair",sha256=digest(fixed),requestKey=key())
        refused(p,"Check replacement digest","compare",candidate="repair",candidateSha256="0"*64,**opts)
        pair=capture("compare",**candidate_pin)
        last=inspect_voice(p,t)
        assert first["start"]==last["start"] and first["age"]<last["age"]
        assert c("session.attach")["revision"]==p.rev
        # Trigger a recurring sound through the game, then listen without
        # any capture events or substitutions. The tap cannot select a cause.
        t.command("input",attachment=t.handle,actions=[dict(type="press",key="KeyB"),dict(type="wait",ms=160)])
        for i in range(3):
            passive=run(p,"listen",attachment=t.handle,bus="effects",frames=86400,leadSamples=8192+37*i)
            if passive["complete"]:
                break
            interrupted.append(passive)
            save(p.out/"interrupted.json",interrupted)
        save(p.out/"listen.json",passive)
        assert passive["complete"] and passive["instance"]==t.scene["instance"]
        assert passive["liveRevision"]==prep["revision"] and passive["build"]==prep["build"]
        raw=passive["tap"]
        assert raw["events"]==[] and not raw["preview"] and not raw["missing"]
        assert raw["buses"]==["effects"] and raw["source"]=="live game mix"
        assert raw["requested"]==raw["range"] and raw["frames"]==86400 and raw["clockBracketed"]
        assert raw["physicalOutput"]=="unmeasured"
        (p.out/"gameplay.wav").write_bytes(fetch(p,raw["wav"]))
        intervals=passive["intervals"]
        assert len(intervals)==passive["mix"]["clicks"]["total"]
        for item,hit in zip(intervals,passive["mix"]["clicks"]["candidates"]):
            x=hit["region"]
            assert item==dict(channel=x["channel"],start=x["start"]+raw["range"][0],
                              end=x["end"]+raw["range"][0])
        # Match relative in-game timing only. Attribution still requires
        # the direct cue test and the unchanged-restoration control above.
        pairs=[(u["start"],v["start"]) for u in intervals for v in intervals if
               u["channel"]=="left" and v["channel"]=="right" and
               u["end"]-u["start"]==1 and v["end"]-v["start"]==4 and
               abs(v["start"]-u["start"]-(16512-7392))<=1]
        assert pairs,intervals[:8]
        continued=inspect_voice(p,t)
        assert continued["start"]==last["start"] and continued["age"]>last["age"]
        assert c("session.attach")["revision"]==p.rev
    assert pair["listenerMatched"] and pair["changed"] and pair["exactRestore"]
    for name,count in [("before",4),("after",0),("restored",None)]:
        row=pair[name]
        examine(row,count)
        assert bool(row["preview"])==(name=="after")
        (p.out/(name+".wav")).write_bytes(fetch(p,row["wav"]))
    assert pair["restored"]["float"]["sha256"]==pair["before"]["float"]["sha256"]
    for name in ("waveform","spectrogram"):
        plot=artifact(c,pair["comparison"][name])
        png(plot)
        (p.out/(name+".png")).write_bytes(plot)
    a,b=(pcm((p.out/name).read_bytes()) for name in ("before.wav","after.wav"))
    changed=[[i//2,i%2] for i,(x,y) in enumerate(zip(a,b)) if x!=y]
    expected=[[2400+k*24000+frame,ch] for k in range(2) for frame,ch,_,_ in prep["errors"]]
    assert changed==expected,changed[:18]
    report=dict(**prep,instance=pair["instance"],continuous=[first,last,continued],
                gameplayInjected=0,gameplayPairs=pairs,
                heldVoice="ambient/held",measuredBus="effects",interrupted=len(interrupted),
                hits=[pair[n]["clicks"]["total"] for n in ("before","after")],liveSamplesChanged=changed,
                liveBefore=pair["before"]["wav"]["sha256"],liveAfter=pair["after"]["wav"]["sha256"],
                liveRestored=pair["restored"]["wav"]["sha256"],restoredFloat=True,
                physicalOutput="unmeasured",listenerMatched=pair["listenerMatched"],
                savedRevision=p.rev,previewDeniedReadOnly=True,originalPreserved=True)
    save(p.out/"report.json",report)
    print("verified",report["hits"],len(changed),"changed channel samples",len(interrupted),"interrupted")

if __name__=="__main__":
    p=Project(args.out,args.package,HOME/"pe",resume=args.browser)
    if args.browser:
        live(p)
    else:
        matrix(Project(args.out/"matrix",args.package,HOME/"pe"))
        prepare(p)
