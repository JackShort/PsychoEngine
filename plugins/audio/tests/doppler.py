"""Doppler on the public Audio package and a sealed SDK. Synthetic signals only."""
import argparse
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import time

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--sdk",type=Path,required=True)
    cli.add_argument("--package",type=Path,required=True)
    cli.add_argument("--out",type=Path,required=True)
    cli.add_argument("--browser",action="store_true",help="Check a completed export on the same SDK")
    args=cli.parse_args()
    args.sdk=args.sdk.resolve()
    args.out=args.out.resolve()
    args.package=args.package.resolve()
    if not __debug__ or not (args.sdk/"sdk.json").is_file():
        cli.error("Enable assertions and use a sealed SDK")
    if args.out.is_relative_to(args.package) or args.out.is_relative_to(args.sdk):
        cli.error("Choose an output directory outside the package and SDK")
    os.environ["AUDIO_TEST_HOME"]=str(args.sdk)

from agent import HOME, PLUGIN, Project, artifact, digest, fingerprint, key, read, save, tone
from audio import UI, read_wave
from author import await_build

# The automatic pass has five constant-velocity intervals. Thereafter the
# same voice stays alive while the live test steers the two bodies by key.
GAME = """
return {step(f){
  const t=f.tick
  let z=31,l=0,mode=f.state.mode||"hold"
  if(t<=24)z=32-t
  else if(t<=47)z=t-16
  else if(t<=70)l=(t-47)*0.5
  else if(t<=93)l=(93-t)*0.5
  else if(t<=116){l=t-93;z=31+l}
  else if(t===117){z=50;l=23}
  else if(t===118){z=54;l=23}
  else if(t===119){z=53;l=23}
  else if(t===120){z=53;l=24}
  else if(t===121){z=23;l=24}
  else if(t===122){z=23;l=23}
  else if(t===123){z=54;l=23}
  else {
    if(f.pressed.away)mode="away"
    if(f.pressed.follow)mode="follow"
    if(f.pressed.hold)mode="hold"
    z=f.state.z+(mode==="hold"?0:1)
    l=f.state.l+(mode==="follow"?1:0)
  }
  const audio=useLibrary("pass").step(f,f.state.audio,{
    listener:{at:[0,1,l],room:"court",cut:t===120},
    sources:{hum:{at:[0,1,z],cut:t===119||t===123}}
  })
  return {state:{audio,mode,z,l}}
}}
"""

PORTAL = """
return {step(f){
  const n=f.tick<3?0:f.tick<5?1:2
  const audio=useLibrary("hall").step(f,f.state.audio,{
    listener:{at:[-4,1,4-n],room:"street"},portals:{gate:f.tick===2||f.tick===3},
    sources:{organ:{at:[4,1,4+n]}}
  })
  return {state:{audio}}
}}
"""

def compile_scene(p, doc, game, files=(), extra=()):
    c=p.call
    code=(p.package/"examples/install.psy").read_text()
    def install(commit):
        return c("script.run",source=code,input=dict(args=doc,files=files,sha256=p.sha,
                 commit=commit),requestKey=key())["result"]
    plan=install(False)
    assert c("session.attach")["revision"]==p.rev
    result=install(True)
    p.rev=result["revision"]
    assert result["budget"]==plan["budget"]
    pin=dict(id="recipe",document=doc["name"],sha256=result["recipeSha256"])
    replay=p.cook("arrange",{},[*files,pin])["report"]
    assert replay["install"]==plan["install"] and replay["recipeSha256"]==pin["sha256"]
    ops=[dict(op="script.set",id="game",source=game),
         dict(op="terrain.configure",value={"form":"void","water":"dry"}),
         dict(op="game.set",field="environment.vegetation",value=0),
         dict(op="game.set",field="play.audio.reverb",value=0),*extra]
    p.rev=c("scene.patch",base=p.rev,ops=ops,requestKey=key())["revision"]
    bank=c("audio.inspect",bake=True)
    assert sum(g["unitsPerSample"] for g in bank["graphs"])==result["budget"]["unitsPerSample"]
    return replay

def observe(p, ticks, source, checkpoint=None):
    c=p.call
    run=c("run.start",revision=p.rev,requestKey=key())["run"]
    states,marks={},{}
    snapshot=None
    start=0
    for t in ticks:
        step=c("run.step",run=run,expectedTick=start,ticks=t-start,requestKey=key())
        assert not step.get("error") and step["tick"]==t,step
        start=t
        states[t]=c("play.inspect",run=run)["state"]["audio"]["sources"][source]
        marks[t]=step["digest"]
        if t==checkpoint:
            snapshot=c("run.snapshot",run=run,expectedTick=t,requestKey=key())["snapshot"]
    return run,states,marks,snapshot

def mix(p,run,name,starts,stops):
    take=p.call("audio.render",run=run,requestKey=key())
    raw=read_wave(p.call,take)
    (p.out/(name+".wav")).write_bytes(raw)
    info=take["report"]
    voices=info["continuous"]
    assert not info["clipped"] and 0.01<info["peak"]<1
    assert [voices[k] for k in ("starts","stops","dropped","stolen")]==[starts,stops,0,0]
    metrics={k:info[k] for k in ("rate","samples","peak","rms","clipped","firstSignal")}
    metrics.update({k:voices[k] for k in ("starts","stops","edits","dropped","stolen")})
    metrics.update(sha256=digest(raw),floatDigest=info["digest"])
    return raw,metrics

def frequency(values, rate):
    # Sub-sample rising crossings of the measured left channel.
    edges=[i+a/(a-b) for i,(a,b) in enumerate(zip(values,values[1:])) if a<=0<b]
    assert len(edges)>30, "missing tone"
    return rate*(len(edges)-1)/(edges[-1]-edges[0])

def motion(p):
    assert p.call("plugin.package.test",id="audio",revision=p.rev,examples=True)["ok"]
    data=tone(4410,44100,440,1)
    sample=p.add("carrier",data)
    doc=dict(name="pass",revision="steps",acoustics=dict(
        everyTicks=60,motionMs=12,rays=1,terrain=False,rooms={"court":dict(size=0,send=0)},
        emitters={"hum":dict(at=[0,1,31],room="court",reference=1500,range=10000,gain=0.65,
            doppler={},source=dict(type="sample",file="carrier"))}))
    controls={"move":False,"actions":[dict(id=a,key=k) for a,k in (
        ("away","KeyK"),("follow","KeyJ"),("hold","KeyH"))]}
    layout=compile_scene(p,doc,GAME,[sample],[dict(op="ui.set",source=UI),
        dict(op="game.set",field="play.controls",value=controls)])
    assert layout["samples"]["carrier"]["sha256"]==digest(data)
    ticks=[1,2,15,25,48,70,71,94,117,118,119,120,121,122,123,132]
    run,states,marks,snapshot=observe(p,ticks,"hum",70)
    # Motions change before the second ray probe at tick 61.
    assert states[48]["nextProbe"]==61
    expected={1:1,2:343/283,25:343/403,48:373/343,71:313/343,94:1,
              117:1.5,118:0.666667,119:1}
    for t,v in expected.items():
        d=states[t]["doppler"]
        assert d["tick"]==t and abs(d["ratio"]-v)<=0.00000051,d
        assert d["limited"]==(t in (117,118))
    for t,reason in [(119,"cut"),(120,"cut"),(121,"speed"),(122,"coincident"),(123,"cut")]:
        d=states[t]["doppler"]
        assert d["reason"]==reason and d["ratio"]==1,d
    raw,meter=mix(p,run,"reader",1,0)
    pcm=list(x[0] for x in struct.iter_unpack("<hh",raw[44:]))
    measured=[]
    for t,a,b in [(2,11,23),(25,28,46),(48,51,69),(71,74,92),(94,97,115)]:
        hz=frequency(pcm[a*800:b*800],48000)
        target=440*expected[t]
        assert abs(hz-target)<0.01,(t,hz,target)
        measured.append(dict(start=a*800,end=b*800,expectedHz=target,observedHz=hz))
    # Completely independent absolute clock, including sound propagation.
    voice="pass_s_hum"
    knobs={"tone":20000,"amp":0.65,"pan":0,"tight":0,"wide":0}
    plan=[dict(sample=800,parameter=voice+"_"+name,value=v) for name,v in knobs.items()]
    plan.extend(dict(sample=t*800,parameter=voice+"_rate",value=round(v,6)) for t,v in expected.items() if t!=1)
    plan.append(dict(sample=800+round(31*48000/343),cue=voice,instance=voice,bus="effects",priority=2))
    plan.sort(key=lambda r:r["sample"])
    c=p.call
    fixed=c("audio.render",revision=p.rev,mix=dict(events=plan,samples=meter["samples"]),requestKey=key())
    assert read_wave(c,fixed)==raw and fixed["report"]["digest"]==meter["floatDigest"]
    assert meter["edits"]==len(plan)-1
    # Seeking into an active ramp must carry the sample cursor and exact pitch.
    suffix=c("audio.render",run=run,fromTick=71,requestKey=key())
    assert read_wave(c,suffix)[44:]==raw[44+71*800*4:]
    assert c("run.restore",run=run,snapshot=snapshot,expectedTick=132,requestKey=key())["digest"]==marks[70]
    assert c("run.step",run=run,ticks=62,expectedTick=70,requestKey=key())["digest"]==marks[132]
    assert read_wave(c,c("audio.render",run=run,requestKey=key()))==raw
    assert (p.root/"assets/carrier.wav").read_bytes()==data
    config=dict(layout["install"]["audio"],reverb=0)
    schedule=dict(hold=True,counts=[1,meter["edits"],0,0],expected=digest(raw[44:]),samples=meter["samples"],
                  events=plan,plugin=read(p.package/"dsp.json"),files=["carrier"],config=config)
    report=dict(meters=meter,windows=measured,checkpoint=70,seek=71,manualExact=True,restoredExact=True,
                sourceSha256=digest(data),recipe=layout["recipeSha256"],budget=layout["budget"],
                path={t:s["doppler"] for t,s in states.items()})
    save(p.out/"reader.json",report)
    print("measured Hz",[round(m["observedHz"],3) for m in measured],flush=True)
    return report,run,marks,schedule

def portal(p):
    doc=read(p.package/"examples/hall.json")
    del doc["music"]
    a=doc["acoustics"]
    a["emitters"]["organ"].update(at=[4,1,4],doppler={})
    a["rooms"]["passage"]=dict(size=0.2,send=0)
    a["portals"]={"gate":dict(at=[-2,1,0],**{"from":"street","to":"passage"},open=False),
                  "door":dict(at=[3,1,0],**{"from":"passage","to":"nave"})}
    wall=dict(op="create",id="partition",at=[0,1,4],components={
        "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.2,1.4,1]}}})
    compile_scene(p,doc,PORTAL,extra=[wall])
    _,s,_,_=observe(p,[1,2,3,4,5],"organ")
    assert [s[t]["facts"]["path"] for t in s]==[[],["gate","door"],["gate","door"],[],[]]
    assert s[2]["doppler"]["ratio"]==s[4]["doppler"]["ratio"]==1
    indirect=(343+180/math.sqrt(13))/(343+300/math.sqrt(26))
    direct=(343-240/math.sqrt(80))/(343+240/math.sqrt(80))
    for t,expected in [(3,indirect),(5,direct)]:
        assert abs(s[t]["doppler"]["ratio"]-expected)<0.00000051,(s[t],expected)
    return {t:dict(route=x["facts"]["path"],metres=x["facts"]["metres"],motion=x["doppler"])
            for t,x in s.items()}

def full_score(p):
    # 6 starts + 6 beat edits + 3 * (5 room controls + start + rate) = 33.
    # The third rate update can wait. Its start and every music cue cannot.
    music=dict(bpm=150,initial="quiet",sections={"quiet":{},"live":{k:0.05 for k in "abcdef"}},
               stems={k:dict(source=dict(type="oscillator",hz=200+i*53)) for i,k in enumerate("abcdef")})
    doc=dict(name="arena",revision="full",music=music,acoustics=dict(
        rooms=dict(yard=dict(size=0.21,send=0.12)),terrain=False,rays=1,everyTicks=1,
        emitters={k:dict(at=[0,1,2],room="yard",doppler={},source=dict(type="oscillator",hz=92+48*i),
                         gain=0.2) for i,k in enumerate("abc")}))
    script="""
    return {step(f){
      const e={at:[0,1,1.5+0.5*f.tick],enabled:f.tick>=2}
      const audio=useLibrary("arena").step(f,f.state.audio,{
        section:"live",music:f.tick>=2,listener:{at:[0,1,0],room:"yard"},sources:{a:e,b:e,c:e}
      })
      return {state:{audio}}
    }}
    """
    bank=compile_scene(p,doc,script)
    assert bank["budget"]["unitsPerSample"]==93
    c=p.call
    run=c("run.start",revision=p.rev,requestKey=key())["run"]
    rows=[]
    for t in range(1,4):
        step=c("run.step",run=run,expectedTick=t-1,ticks=1,requestKey=key())
        assert step["tick"]==t and not step.get("error"),step.get("error")
        state=c("play.inspect",run=run)["state"]["audio"]
        deferred=[k for k,s in state["sources"].items() if s["doppler"]["deferred"]]
        rows.append(dict(tick=t,commands=state["commands"],deferred=deferred))
        if t==2:
            assert state["commands"]==32 and deferred==["c"]
            assert state["music"]["last"]["sample"]==1600
            assert all(v["last"]["sample"]==1600+round(2.5*48000/343) for v in state["sources"].values())
        if t==3:
            assert not deferred
            assert all(abs(v["controls"]["rate"]-343/373)<1e-6 for v in state["sources"].values())
    _,metrics=mix(p,run,"ensemble",9,0)
    return dict(budget=bank["budget"],ticks=rows,meters=metrics)

def flyby(p,shift):
    doc=p.cook("describe",{},[])["report"]["examples"]["flyby"]
    assert doc==read(p.package/"examples/flyby.json")
    if not shift:
        for e in doc["acoustics"]["emitters"].values():
            del e["doppler"]
    layout=compile_scene(p,doc,(p.package/"examples/flyby.psy").read_text())
    run,states,_,_=observe(p,[1,30,97,164,225],"motor")
    name="flyby" if shift else "control"
    raw,metrics=mix(p,run,name,2,2)
    if shift:
        assert states[30]["doppler"]["ratio"]>1.2
        assert states[97]["doppler"]["ratio"]==1
        assert states[164]["doppler"]["ratio"]<0.85
    else:
        assert all("doppler" not in x for x in states.values())
    def rms(ch,a,b):
        x=[v[ch] for v in struct.iter_unpack("<hh",raw[44+a*3200:44+b*3200])]
        return math.sqrt(sum((v/32768)**2 for v in x)/len(x))
    sides=[[rms(i,a,b) for i in (0,1)] for a,b in [(55,80),(119,144)]]
    assert sides[0][0]>2*sides[0][1] and sides[1][1]>2*sides[1][0],sides
    return dict(metrics,stereoRms=sides,recipe=layout["recipeSha256"],budget=layout["budget"])

def compare_flybys(p):
    out=p.out.parent
    files=[p.add(k,(out/k/(k+".wav")).read_bytes()) for k in ("control","flyby")]
    ab=p.cook("analyze",dict(compare="control",output="flyby"),files)
    report=ab["report"]
    for name in ("waveform","spectrogram"):
        (out/(name+".png")).write_bytes(artifact(p.call,ab["files"][name]))
    save(out/"comparison.json",report)
    assert abs(report["before"]["loudness"]["lufs"]-report["after"]["loudness"]["lufs"])<0.25
    assert report["before"]["clippedSamples"]==report["after"]["clippedSamples"]==0

def live(p,build):
    # The macOS headless shell can mix a film without exposing any WebGPU
    # adapter. Prefer the SDK's full Chrome launcher for a rendered game.
    selected=Path(p.call.env.get("CHROMIUM",""))
    if sys.platform=="darwin" and selected.name=="chrome-headless-shell":
        cache=Path.home()/"Library/Caches/ms-playwright"
        if any(cache.glob("chromium-*/chrome-mac-*/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing")):
            p.call.env.pop("CHROMIUM",None)
    def runtime(op,**options):
        return p.call("runtime."+op,requestKey=key(),**options)
    instance=runtime("open",build=build,controls=True,width=800,height=500)["instance"]
    try:
        control=runtime("attach",instance=instance,access="control")["attachment"]
        def press(name):
            runtime("input",attachment=control,actions=[dict(type="press",key=name),dict(type="wait",ms=270)])
        press("Enter")
        taps=[]
        interrupted=[]
        files=[]
        for label,command,ratio in [("hold",None,1),("away","KeyK",343/403),("follow","KeyJ",1)]:
            if command:
                press(command)
            for _ in range(80):
                info=p.call("runtime.audio",attachment=control)
                state=info.get("mixer",{}).get("graphs",{}).get("continuous",{}).get("state") or {}
                knob=state.get("parameters",{}).get("pass_s_hum_rate",{})
                if state.get("edits",0)>=13 and abs(knob.get("value",0)-ratio)<1e-5:
                    break
                time.sleep(0.08)
            else:
                save(p.out/"unready.json",info)
                raise AssertionError("reader not ready")
            rate=info["sampleRate"]
            for attempt in range(3):
                t=runtime("audioCapture",attachment=control,buses=["effects"],listener="camera",
                          frames=round(rate*0.32),leadSamples=7000)
                save(p.out/f"{label}-{attempt}.json",t)
                if t["complete"]:
                    break
                assert t["droppedRanges"]
                interrupted.append(dict(label=label,dropped=t["droppedRanges"]))
            assert t["complete"] and t["range"]==t["requested"] and not t["droppedRanges"]
            assert (instance,build,p.rev)==(t["instance"],t["build"],t["revision"])
            assert not t["scheduled"] and not t.get("preview") and t["source"]=="live game mix"
            assert t["buses"]==["effects"] and t["sampleRate"]==rate
            float_pcm=artifact(p.call,t["floatArtifact"])
            hz=frequency([x[0] for x in struct.iter_unpack("<ff",float_pcm)],rate)
            assert abs(hz-440*ratio)<0.1,(label,hz)
            wav=artifact(p.call,t["artifact"])
            (p.out/(label+".wav")).write_bytes(wav)
            files.append(dict(id=label,artifact=t["artifact"]["id"],sha256=digest(wav)))
            d=t["diagnostics"]
            assert d["physicalOutput"]=="unmeasured"
            status=d["after"]["state"]
            assert (status["starts"],status["stops"],status["dropped"],len(status["active"]))==(1,0,0,1)
            voice=status["active"][0]
            assert voice["instance"]=="pass_s_hum"
            reader=voice["readers"]["raw"]
            assert reader["loop"] and not reader["finished"]
            taps.append(dict(label=label,sampleRate=rate,interval=t["range"],frames=t["frames"],
                observedHz=hz,expectedHz=440*ratio,levels=t["analysis"]["levels"],
                stamps=[t["stamps"][x] for x in (0,-1)],sha256=digest(wav),
                start=voice["start"],age=voice["age"],wraps=reader["wraps"],
                streamLate=d.get("lateStreamCommands"),deviceGaps=d.get("streamDiscontinuities")))
            print("live",label,round(hz,3),"Hz",flush=True)
        assert len({t["start"] for t in taps})==1
        for field in ("age","wraps"):
            assert all(a[field]<b[field] for a,b in zip(taps,taps[1:]))
        ab=p.cook("analyze",dict(compare="hold",output="away",
            sources={k:dict(origin="capture") for k in ("hold","away")}),files[:2])
        for name in ("waveform","spectrogram"):
            (p.out/(name+".png")).write_bytes(artifact(p.call,ab["files"][name]))
        report=dict(build=build,instance=instance,revision=p.rev,package=p.sha,
                    injectedEvents=0,physicalOutput="unmeasured",interrupted=interrupted,
                    taps=taps,difference=ab["report"]["difference"])
        save(p.out.parent/"live.json",report)
    finally:
        runtime("close",instance=instance)

def export(p,run,marks,schedule):
    c=p.call
    job=await_build(c,c("build.create",revision=p.rev,requestKey=key()))
    assert job["state"]=="succeeded",job
    build=job["build"]
    assert c("build.verify",build=build)["verified"]>8
    c("export.web",build=build,path="dist/audio",requestKey=key())
    base=next((p.root/"dist/audio").rglob("world.json")).parent
    player=digest((base/"player_bg.wasm").read_bytes())
    assert player==read(HOME/"sdk.json")["files"]["target/client/player_bg.wasm"]["sha256"]
    replay=p.out/"recording.json"
    save(replay,c("run.recording",run=run)["recording"])
    portable=json.loads(subprocess.check_output(
        ["node",HOME/"tests/plugins/navigation_sdk.mjs",base,replay,json.dumps(marks)]))
    save(p.out/"schedule.json",dict(schedule,build=build))
    return dict(build=build,player=player,revision=p.rev,portable=portable)

if __name__=="__main__":
    sdk=digest((HOME/"sdk.json").read_bytes())
    if args.browser:
        report=read(args.out/"report.json")
        p=Project(args.out/"moving",args.package,HOME/"pe",resume=True)
        assert sdk==report["sdk"] and p.sha==report["package"] and p.rev==report["export"]["revision"]
        base=next((p.root/"dist/audio").rglob("world.json")).parent
        assert digest((base/"player_bg.wasm").read_bytes())==report["export"]["player"]
        film=json.loads(subprocess.check_output(
            ["node",PLUGIN/"tests/film.mjs",base,p.out/"schedule.json",HOME],text=True).splitlines()[-1])
        save(args.out/"film.json",film)
        print("film",film["film"],flush=True)
        live(p,report["export"]["build"])
        raise SystemExit()
    if args.out.exists():
        cli.error("Choose a fresh output path")
    def fresh(name):
        return Project(args.out/name,args.package,HOME/"pe")
    p=fresh("moving")
    reader,run,marks,schedule=motion(p)
    export_data=export(p,run,marks,schedule)
    report=dict(sdk=sdk,package=p.sha,engine=fingerprint(p.call.binary),reader=reader,export=export_data,
                fullScore=full_score(fresh("ensemble")),portal=portal(fresh("portal")),flyby=flyby(fresh("flyby"),True),
                control=flyby(fresh("control"),False))
    compare_flybys(fresh("analysis"))
    save(args.out/"report.json",report)
