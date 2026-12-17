"""A recording, reversible repair and sustained note in a running game."""
import subprocess
from tap import *
from author import await_build
from audio import UI, read_wave

F0, F1 = 221.75, 449.25


def soundscape(recording=False):
    return dict(reverb=0,
        parameters={"toneHz":dict(min=70,max=880,default=F0,smoothMs=25)},
        cues={"beep":dict(file="recorded",bus="dialogue")} if recording else {},
        graphs={"held":dict(continuous=True,fade=.006,bus="effects",nodes=[
            dict(id="body",type="plugin",plugin="audio",node="glass",
                 controls=dict(hz=dict(parameter="toneHz"),depth=0,level=.23))])})


def build(p, cfg, export=False):
    c = p.call
    p.rev = c("scene.patch",base=p.rev,ops=[
        dict(op="game.set",field="play.audio",value=cfg),
        dict(op="game.set",field="play.sdk",value=dict(version=1,actorView="none")),
        dict(op="terrain.configure",value={"form":"void","water":"dry"}),
        dict(op="game.set",field="environment.vegetation",value=0),
        dict(op="ui.set",source=UI),
    ],requestKey=key())["revision"]
    job = await_build(c,c("build.create",revision=p.rev,requestKey=key()))
    assert job["state"] == "succeeded", job
    name = job["build"]
    assert c("build.verify",build=name)["verified"] > 8
    if export:
        c("export.web",build=name,path="dist/test",requestKey=key())
        path = next((p.root/"dist/test").rglob("world.json")).parent
        assert not any(path.rglob("audio-page.mjs"))
        assert all(b"__developmentAudio" not in f.read_bytes() for f in path.rglob("*.mjs"))
        return name, path
    return name


def record(p):
    # Dry output from the plugin instrument in a live game. Keep exactly
    # the recorded bytes with no reconstruction or offline substitution.
    with player(p,build(p,soundscape())) as tap:
        rate = tap.rate
        events = [dict(cue="held",instance="take",offset=round(.025*rate)),
                  dict(stop="take",offset=round(1.21*rate))]
        take, raw, _ = tap.read("source",["effects"],round(1.25*rate),events)
        assert take["analysis"]["levels"]["samplePeak"] > .02
        assert not take.get("preview") and len(take["scheduled"]) == 2
        return raw, tap.report


def repair(p, pin):
    c = p.call
    settings = read(p.package/"examples/loop.json")
    settings["steps"][0].update(start=4800,end=56640)
    # Keep both audition files at the same level. Normalization is
    # independently covered by the chord and editing tests.
    assert settings["steps"].pop()["op"] == "normalize"
    settings["output"] = "smooth"
    recipe = p.cook("edit", settings, [pin])
    doc = p.apply("circle", recipe)
    replay = p.cook("edit", {}, [pin,dict(id="recipe",document="circle",sha256=doc["digest"])])
    assert replay["report"] == recipe["report"]
    r = replay["report"]
    before, after = r["before"], r["after"]
    assert before["frames"] == 51840 and after["frames"] == 48000
    assert after["loops"][0]["start"] == 0 and after["loops"][0]["end"] == 48000
    assert before["seam"]["residual"] > after["seam"]["residual"]*10, (before["seam"],after["seam"])
    for product, suffix in [("result","wav"),("waveform","png"),("spectrogram","png"),("source","json")]:
        item = replay["files"][product]
        data = artifact(c,item)
        assert digest(data) == recipe["files"][product]["metadata"]["sha256"]
        (p.out/f"edit-{product}.{suffix}").write_bytes(data)
    result = replay["files"]["result"]["metadata"]["sha256"]
    p.bake("repair",replay)
    baked = c("asset.inspect",id="repair")["asset"]
    assert baked["settings"]["derived"]["sha256"] == result
    return dict(recipe=doc["digest"],source=pin["sha256"],result=result,
        branch=doc["value"]["revision"],bakeRevision=p.rev,exactReplay=True,
        trimmed=before["frames"],frames=after["frames"],loops=after["loops"],
        before=before["seam"],after=after["seam"],cost=replay["cost"])


def compare(p, tap, bake):
    c, handle = p.call, tap.handle
    params = dict(action="preview",cue="beep",revision=p.rev,asset="repair")
    reject("runtime_read_only",c,"runtime.audition",attachment=tap.watch,requestKey=key(),**params)
    reject("checksum",c,"runtime.audition",attachment=handle,requestKey=key(),sha256="0"*64,**params)
    spec = (["dialogue"], round(2.67*tap.rate),
            [dict(cue="beep",repeat=2,offset=round(.04*tap.rate))])
    first, original, a = tap.read("before",*spec)
    assert not first.get("preview")
    held = tap.command("audition",attachment=handle,sha256=bake["result"],**params)
    assert held["preview"]["sha256"] == bake["result"]
    token = held["preview"]["preview"]
    try:
        second, edited, b = tap.read("after",*spec)
        assert second["preview"]["preview"] == token
    finally:
        reset = tap.command("audition",attachment=handle,action="restore",preview=token)
        assert reset["restored"]["preview"] == token and not reset.get("preview")
    third, restored, a2 = tap.read("restored",*spec)
    assert not third.get("preview")
    assert first["analysis"]["axes"] == second["analysis"]["axes"] == third["analysis"]["axes"]
    assert first["listener"] == second["listener"] == third["listener"]
    assert [len(t["scheduled"]) for t in (first,second,third)] == [2,2,2]
    assert original != edited and sum(abs(i-j) for i,j in zip(a,b))/len(a) > .02
    error = max(abs(i-j) for i,j in zip(a,a2))
    assert error < 5e-5, error
    assert p.rev == c("session.attach")["revision"] == bake["bakeRevision"]
    def metrics(t,x):
        indices = [int(e["offset"]) for e in t["scheduled"]]
        i = indices[1]
        here = x[i]-x[i-1]
        adjacent = .5*((x[i+1]-x[i])+(x[i-1]-x[i-2]))
        left, right = (max(map(abs,part)) for part in (x[i-192:i],x[i:i+192]))
        return dict(period=indices[1]-indices[0],jump=abs(here),leftPeak=left,rightPeak=right,
                    slopeResidual=abs(here-adjacent),peak=max(left,right))
    source,loop = metrics(first,a),metrics(second,b)
    assert source["period"] == round(tap.rate*1.25), source
    assert loop["period"] == tap.rate, loop
    assert abs(first["analysis"]["levels"]["peakDbfs"]-second["analysis"]["levels"]["peakDbfs"]) < .05
    assert min(loop["leftPeak"],loop["rightPeak"]) > .015,loop
    assert loop["jump"] < .05*loop["peak"] and loop["slopeResidual"] < .01*loop["peak"], loop
    # Measure both complete takes in the same independent Audio analysis.
    inputs = [dict(id=k,artifact=t["artifact"]["id"],sha256=t["artifact"]["metadata"]["sha256"])
              for k,t in [("before",first),("after",second)]]
    match = p.cook("analyze",dict(compare="before",output="after",
            sources={k:dict(origin="capture") for k in ("before","after")}),inputs)
    for name in ("waveform","spectrogram"):
        (p.out/f"pair-{name}.png").write_bytes(artifact(c,match["files"][name]))
    save(p.out/"pair-analysis.json",match["report"])
    return dict(source=source,loop=loop,previewRevision=p.rev,
        timelineRevision=tap.scene["revision"],listener=first["listener"],axes=first["analysis"]["axes"],
        readOnlyDenied=True,badChecksumDenied=True,unchangedHead=True,restoreMaxError=error,
        restoreExact=original==restored,delta=match["report"]["difference"])


def hold(p, tap, cfg):
    # Every command position originates as an integer on the 48 kHz clock.
    # Capture offsets use the actual AudioContext rate.
    events = [
        dict(parameter="toneHz",value=F0,sample=0),
        dict(cue="held",instance="note",sample=1941),
        dict(parameter="toneHz",value=F1,sample=14641),
        dict(stop="note",sample=25739)]
    total = 35040
    r = tap.rate
    device = []
    for event in events:
        out = dict(event)
        out["offset"] = round(out.pop("sample")*r/48000)
        device.append(out)
    g, _, active = tap.read("sustain",["effects"],round(total*r/48000),device)
    assert [s["offset"] for s in g["scheduled"]] == [s["offset"] for s in device]
    d = g["diagnostics"]
    diff = {k:d["after"]["state"][k]-d["before"]["state"][k]
            for k in ("starts","stops","edits","dropped")}
    assert diff == dict(starts=1,stops=1,edits=2,dropped=0), diff
    assert not d["after"]["state"]["active"]
    assert d["lateTransportCommands"] == 0 and d["transportCommands"] >= 4
    assert d["after"]["listenerLeadSamples"] >= 576

    plan = dict(events=events,samples=total)
    offline = p.call("audio.render",revision=tap.scene["revision"],mix=plan,requestKey=key())
    ref = read_wave(p.call,offline)
    (p.out/"sustain-reference.wav").write_bytes(ref)
    pcm = [x/32768 for x,_ in struct.iter_unpack("<hh",ref[44:])]
    def pitch(x, rate, start):
        part = x[round(rate*start):round(rate*(start+.14))]
        crossings = [i+a/(a-b) for i,(a,b) in enumerate(zip(part,part[1:])) if a<=0<b]
        return rate*(len(crossings)-1)/(crossings[-1]-crossings[0])
    estimates = {}
    for keyname,x,rate in (("live",active,r),("reference",pcm,48000)):
        low = pitch(x,rate,.093)
        high = pitch(x,rate,.366)
        floor = min(max(abs(v) for v in x[i:i+192])
                    for i in range(round(rate*.26),round(rate*.36),192))
        assert floor > .01 and abs(low-F0)<1 and abs(high-F1)<1,(low,high,floor)
        estimates[keyname] = dict(beforeHz=low,afterHz=high,transitionWindowMinPeak=floor)
    # Compare the actual wet-free tap and the reference waveform. Fit only
    # a common positive gain and a single signed whole-device-frame shift.
    # A restart or an independently slipped control changes their phase.
    def sample(i):
        k = i*48000/r
        f = int(k)
        return pcm[f]+(pcm[f+1]-pcm[f])*(k-f)
    indices = range(round(.065*r),round(.52*r),3)
    dry = [sample(i) for i in indices]
    power = sum(x*x for x in dry)
    def align(offset):
        gain = sum(x*active[i+offset] for i,x in zip(indices,dry))/power
        if gain <= 0:
            return float("inf"),0,offset
        error = sum((x*gain-active[i+offset])**2 for i,x in zip(indices,dry))
        return math.sqrt(error/power)/gain,gain,offset
    def first(x):
        threshold = max(map(abs,x))*.02
        return next(i for i,v in enumerate(x) if abs(v)>threshold)
    onset = first(active)-round(first(pcm)*r/48000)
    # Fit the audible onset too, so an old clock slip produces an
    # actionable frame count. A large best fit is still a failed check.
    offsets = set(range(-3,4)) | set(range(onset-3,onset+4))
    error,gain,drift = min(align(k) for k in offsets if abs(k) < round(.06*r))
    clock = d["before"]["timing"]["device"]
    assert abs(drift)<=1 and error<.025, dict(gain=gain,relativeError=error,
        bestOffsetFrames=drift,signalOnsetDelta=onset,priorClock=clock)
    simultaneous = [*device]
    simultaneous.insert(2,dict(cue="beep",offset=round(.105*r)))
    both,_,_ = tap.read("simultaneous",["effects","dialogue"],round(1.47*r),simultaneous)
    assert all(x["peak"]>.01 for x in both["meters"])
    save(p.out/"web.json",dict(**plan,build=tap.scene["build"],config=cfg,
        plugin=read(p.package/"dsp.json"),files=[],hold=True,expected=digest(ref[44:])))
    return dict(**diff,events=events,estimates=estimates,deviceOffsets=[e["offset"] for e in device],
                alignmentFrames=drift,onsetDelta=onset,priorClock=clock,
                gain=gain,relativeError=error,
                simultaneous=both["meters"],nativePCM=digest(ref[44:]))


def remove(p,bake):
    c = p.call
    cfg = dict(reverb=0,graphs={"baked":dict(continuous=True,fade=0,bus="effects",
        nodes=[dict(id="sample",type="sample",file="repair",loop=True)])})
    p.rev = c("scene.patch",base=p.rev,requestKey=key(),ops=[
        dict(op="game.set",field="play.audio",value=cfg)])["revision"]
    plan = dict(samples=100800,events=[dict(cue="baked",instance="one",sample=0)])
    def mix():
        m = c("audio.render",revision=p.rev,mix=plan,requestKey=key())
        assert m["report"]["peak"]>.02 and not m["report"]["clipped"]
        return read_wave(c,m)[44:]
    supported = mix()
    p.rev = c("plugin.package.remove",id="audio",base=p.rev,requestKey=key())["revision"]
    doc = c("plugin.documents",document="circle")["rows"][0]
    assert not doc["installed"] and not doc["active"] and doc["digest"] == bake["recipe"]
    baked = c("asset.inspect",id="repair")["asset"]
    assert baked["settings"]["derived"]["sha256"] == bake["result"]
    data = mix()
    assert data == supported
    first = data[4*240:4*48000]
    second = data[4*48240:4*96000]
    assert first == second and any(first)
    return dict(revision=p.rev,pcmSha256=digest(data),frames=plan["samples"],corePlayback=True,
                pluginInstalled=doc["installed"],sameAudio=True,retainedRecipe=doc["digest"])


def check(p, client):
    home(p,client)
    raw, recording = record(p)
    pin = dict(p.add("recorded",raw,cue="beep"),id="take")
    original = p.call("asset.inspect",id="recorded")["asset"]
    cfg = soundscape(recording=True)
    name, base = build(p,cfg,export=True)
    assert digest((base/"player_bg.wasm").read_bytes()) == digest((client/"player_bg.wasm").read_bytes())
    with player(p,name) as tap:
        bake = repair(p,pin)
        assert recording["captures"]["source"]["wav"] == bake["source"]
        paired = compare(p,tap,bake)
        note = hold(p,tap,cfg)
        takes = tap.report
    film = json.loads(subprocess.check_output(
        ["node",PLUGIN/"tests/film.mjs",base,p.out/"web.json",HOME],text=True,
        timeout=110).splitlines()[-1])
    assert film["sha256"] == note["nativePCM"]
    core = remove(p,bake)
    assert p.call("asset.inspect",id="recorded")["asset"] == original
    assert (p.root/"assets/recorded.wav").read_bytes() == raw
    save(p.out/"report.json",dict(package=p.sha,engineSha256=fingerprint(p.call.binary),
         playerSha256=digest((base/"player_bg.wasm").read_bytes()),sourceUnchanged=True,
         recording=recording,edit=bake,live=takes,comparison=paired,sustain=note,
         film=film,removed=core,privilegedHookInExport=False))

