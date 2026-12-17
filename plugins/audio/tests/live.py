"""Synthetic game, real page and mixer. No injected sounds or microphone."""
from arrange import *
from audio import UI
import time
from tap import clock as clock_details

GAME = """
return {step(f){
  const moved=f.state.moved || f.pressed.retune===true
  const options={
    listener:{at:moved?[2,1,0]:[-2,1,0],room:moved?"nave":"street"},
    portals:{gate:moved}
  }
  if(f.pressed.retune)options.section="crossing"
  return {state:{moved,audio:useLibrary("hall").step(f,f.state.audio,options)}}
}}
"""

def create(p,client):
    c=p.call
    raw=tone(52800,48000,221.75)
    original=p.add("take",raw)
    settings=read(p.package/"examples/loop.json")
    settings["steps"][0].update(start=480,end=52320)
    settings["steps"][-1]["targetDbfs"]=-9
    edit=p.cook("edit",settings,[original])
    recipe=p.apply("circle",edit)
    replay=p.cook("edit",{},[original,dict(id="recipe",document="circle",sha256=recipe["digest"])])
    assert replay["report"]==edit["report"]
    p.bake("seamless",replay)
    after=edit["report"]["after"]
    before=edit["report"]["before"]
    assert after["frames"]==48000 and after["loops"][0]["end"]==48000
    assert before["seam"]["residual"]>10*after["seam"]["residual"]
    assert (p.root/"assets/take.wav").read_bytes()==raw
    data=artifact(c,replay["files"]["result"])
    cfg=read(p.package/"examples/hall.json")
    cfg["music"]["stems"]["drone"]["source"]=dict(type="sample",file="seamless",beats=2)
    cfg["music"]["stems"]["bells"]["source"]=dict(type="sample",file="echo",beats=2)
    files=[dict(id="seamless",asset="seamless",sha256=digest(data)),
           p.add("echo",tone(44100,44100,642,1))]
    layout=compose(p,cfg,files)
    controls={"move":False,"actions":[{"id":"retune","key":"KeyI"}]}
    p.rev=c("scene.patch",base=p.rev,ops=[
        dict(op="script.set",id="game",source=GAME),
        dict(op="game.set",field="play.controls",value=controls),
        dict(op="ui.set",source=UI)
    ],requestKey=key())["revision"]
    home(p,client)
    job=await_build(c,c("build.create",revision=p.rev,requestKey=key()))
    assert job["state"]=="succeeded",job
    build=job["build"]
    assert c("build.verify",build=build)["verified"]>8
    meta=dict(build=build,revision=p.rev,package=p.sha,engineSha256=fingerprint(c.binary),
              playerSha256=digest((client/"player_bg.wasm").read_bytes()),
              arrangement=layout["recipeSha256"],
              loop=dict(sha256=digest(data),frames=after["frames"],source=original["sha256"],
                        before=before["seam"],after=after["seam"]))
    save(p.out/"scene.json",meta)
    print("scene ready",build,flush=True)
    return meta

def active(m):
    return {v["instance"]:v["start"] for v in m["active"]}

def live(p,meta):
    c=p.call
    def runtime(op,**args):
        return c("runtime."+op,requestKey=key(),**args)
    host=runtime("open",build=meta["build"],controls=True,width=800,height=500)
    instance=host["instance"]
    try:
        readonly=runtime("attach",instance=instance)["attachment"]
        control=runtime("attach",instance=instance,access="control")["attachment"]
        def inspect():
            return c("runtime.audio",attachment=readonly)
        first=inspect()
        assert first["build"]==meta["build"] and first["instance"]==instance
        reject("runtime_read_only",c,"runtime.audioCapture",attachment=readonly,requestKey=key())
        reject("runtime_read_only",c,"runtime.audition",attachment=readonly,action="preview",
               cue="take",asset="seamless",revision=meta["revision"],requestKey=key())
        runtime("input",attachment=control,actions=[dict(type="press",key="Enter"),
                                                  dict(type="wait",ms=330)])
        def inspect_ready(edits):
            for _ in range(80):
                info=inspect()
                status=info.get("mixer",{}).get("graphs",{}).get("continuous",{})
                state=status.get("state",{})
                if status.get("ready") and state.get("starts",0)==3 and state.get("edits",0)>=edits:
                    return info
                time.sleep(.08)
            save(p.out/"status.json",info)
            raise AssertionError("inactive game, inspect status.json")
        listener=inspect_ready(5)
        save(p.out/"listener.json",listener)
        rate=listener["sampleRate"]
        takes={}
        interrupted=[]
        def capture(label,buses,frames):
            for attempt in range(3):
                take=runtime("audioCapture",attachment=control,listener="camera",buses=buses,
                             frames=frames,leadSamples=7000)
                if take.get("gap"):
                    assert not take["complete"] and take["droppedRanges"]
                    interrupted.append(dict(tag=label,dropped=take["droppedRanges"]))
                    save(p.out/(label+"-partial"+str(attempt)+".json"),take)
                    time.sleep(take["missingFrames"]/rate+.1)
                else:break
            save(p.out/(label+".json"),take)
            assert take["complete"] and not take["droppedRanges"]
            assert take["requested"]==take["range"] and take["frames"]==frames
            assert take["instance"]==instance and take["revision"]==meta["revision"]
            assert take["build"]==meta["build"] and take["source"]=="live game mix"
            assert take["sampleRate"]==rate and take["channels"]==2
            assert not take["scheduled"] and not take.get("preview")
            assert take["diagnostics"]["physicalOutput"]=="unmeasured"
            assert take["buses"]==buses
            assert take["stamps"][0]["sample"]<=take["range"][0]
            assert take["stamps"][-1]["sample"]>=take["range"][1]
            raw=artifact(c,take["floatArtifact"])
            wav=artifact(c,take["artifact"])
            assert len(raw)==frames*8
            (p.out/(label+".wav")).write_bytes(wav)
            samples=list(struct.iter_unpack("<ff",raw))
            takes[label]=take
            print("tap",label,take["range"],take["analysis"]["levels"]["samplePeak"],flush=True)
            return samples

        score=capture("score",["music"],round(rate*2.15))
        voices=active(takes["score"]["diagnostics"]["after"]["state"])
        assert len(voices)==3
        # The first section holds a single audible repaired loop. The other
        # stem is already running, at zero contribution. No audition sends.
        periodic=max(abs(a-b) for i in range(len(score)-rate)
                     for a,b in zip(score[i],score[i+rate]))
        minimum=min(max(abs(s) for lr in score[i:i+128] for s in lr)
                    for i in range(0,len(score)-128,128))
        assert periodic<.0001 and minimum>.001,(periodic,minimum)
        blocked=capture("blocked",["effects"],round(rate*.43))
        runtime("input",attachment=control,actions=[
            dict(type="down",key="i"),dict(type="wait",ms=120),
            dict(type="up",key="i"),dict(type="wait",ms=300)])
        after=inspect_ready(11)
        save(p.out/"after.json",after)
        time.sleep(.25)
        clear=capture("clear",["effects"],len(blocked))
        new=capture("moved",["music","effects"],round(rate*.43))
        ended=inspect()
        save(p.out/"ended.json",ended)
        for take in takes.values():
            s=take["diagnostics"]["after"]["state"]
            assert active(s)==voices and s["starts"]==3 and not s["dropped"]
        def rms(rows):
            return math.sqrt(sum(v*v for lr in rows for v in lr)/(2*len(rows)))
        assert rms(clear)>rms(blocked)*5
        assert all(m["peak"]>.005 for m in takes["moved"]["meters"])
        return summarize(p,meta,takes,ended,dict(periodicMax=periodic,minWindowPeak=minimum,
            voices=voices,blocked=rms(blocked),clear=rms(clear),sampleRate=rate,
            interrupted=interrupted,deniedPreview=True))
    finally:
        runtime("close",instance=instance)

def summarize(p,meta,takes,ended,metrics):
    files=[]
    for name in ("blocked","clear"):
        clip=takes[name]["artifact"]
        files.append(dict(id=name,artifact=clip["id"],sha256=clip["metadata"]["sha256"]))
    analysis=p.cook("analyze",dict(compare="blocked",output="clear",
        sources={k:dict(origin="capture") for k in ("blocked","clear")}),files)
    save(p.out/"analysis.json",analysis["report"])
    for k in ("waveform","spectrogram"):
        (p.out/(k+".png")).write_bytes(artifact(p.call,analysis["files"][k]))
    mixer=ended["mixer"]
    graphs=mixer["graphs"]
    history=[r for r in mixer["history"] if r.get("continuous")]
    measured=[]
    for name,t in takes.items():
        measured.append(dict(name=name,range=t["range"],buses=t["buses"],
                         levels=t["analysis"]["levels"],bus=t["meters"],
                         wav=t["artifact"]["metadata"]["sha256"],
                         late=t["diagnostics"].get("lateStreamCommands"),
                         details=clock_details(t),tapProcessing=t["tapProcessing"],
                         frames=t["frames"],dropped=t["droppedRanges"],
                         tick=[t["stamps"][k]["tick"] for k in (0,-1)],
                         frame=[t["stamps"][k]["frame"] for k in (0,-1)]))
    # Requested samples use the simulation's origin. The worklet tracks
    # its own start sample. The difference is a mapping of clocks, not
    # physical speaker latency. Check timelines and reader wrap counts.
    requested={v["instance"]:800*v["tick"]+v["offsetSamples"] for v in history}
    scheduled={v["instance"]:v["clockSample"] for v in history}
    state=graphs["continuous"]["state"]
    started=active(state)
    assert requested==dict(hall_m_bells=917,hall_m_drone=917,hall_s_organ=1640)
    def gap(timeline):
        return timeline["hall_s_organ"]-timeline["hall_m_drone"]
    def music(timeline):
        return timeline["hall_m_bells"]-timeline["hall_m_drone"]
    assert all(music(t)==0 for t in [requested,scheduled,started])
    assert gap(scheduled)==gap(started)
    for voice in state["active"]:
        raw=voice.get("readers",{}).get("raw")
        if raw:
            whole,fraction=divmod(voice["age"]*raw["sourceRate"],48000)
            expected=divmod(whole,raw["end"]-raw["start"])
            assert expected==(raw["wraps"],raw["frame"]-raw["start"])
            assert abs(raw["fraction"]-fraction/48000)<1e-8
            assert raw["loop"] and raw["wraps"]>=2 and not raw["finished"]
    end=state["parameters"]["hall_m_bells_amp"]["endSample"]
    assert end==state["parameters"]["hall_m_drone_amp"]["endSample"]
    grid=(end-6000-started["hall_m_bells"])%24000
    grid=min(grid,24000-grid)
    intervals=dict(voices=history,requested=requested,graphScheduled=scheduled,
                   workletStarted=started,requestedSpacing=gap(requested),observedSpacing=gap(started),
                   observedBeatDelta=grid,rebases=graphs["rebases"],mixLate=mixer["late"],
                   workletLate=graphs["continuous"]["late"],
                   timing=graphs["continuous"]["timing"],
                   listenerLeadSamples=graphs["continuous"]["listenerLeadSamples"],
                   state=graphs["continuous"]["state"])
    report=dict(**meta,source="live game mix",injectedEvents=0,physicalOutput="unmeasured",
                taps=measured,clock=intervals,metrics=metrics,
                difference=analysis["report"]["difference"])
    save(p.out/"report.json",report)
    print("verified",p.out/"report.json")

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--engine",type=Path,default=ENGINE/"target/release/engine")
    cli.add_argument("--package",type=Path,default=CACHE/"package")
    cli.add_argument("--client",type=Path,default=ENGINE/"target/client")
    cli.add_argument("--out",type=Path,required=True)
    cli.add_argument("--resume",action="store_true",help="Reuse this sealed synthetic game")
    args=cli.parse_args()
    p=Project(args.out,package=args.package,binary=args.engine,resume=args.resume)
    if args.resume:
        fixture=read(p.out/"scene.json")
        assert p.sha==fixture["package"] and p.rev==fixture["revision"]
        assert fingerprint(p.call.binary)==fixture["engineSha256"]
        p.call.env["ENGINE_HOME"]=str(HOME if (HOME/"sdk.json").exists() else p.out/"home")
    else:
        fixture=create(p,args.client)
    live(p,fixture)
