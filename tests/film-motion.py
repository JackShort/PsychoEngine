"""Public camera transport, shutter, EXR, motion and stereo regression.

Use --baseline-only with a frozen pre-stabilization host/client and its JS.
Reuse that output directory with a current host and ENGINE_CINEMA_CLIENT
to compare *the same build*, or use a fresh directory for a self-contained run.
"""
import argparse
from copy import deepcopy
from hashlib import sha256
import json
import math
from pathlib import Path
import statistics
import struct
import subprocess

from film_deformation import read_exr
from gpu_fixture import Client, await_build, digest, key, root


CONTROL = dict(version=1, mode="transport", up=[0, 0, -1])
SMALL = dict(width=320, height=200, preset="review", temporal=4, spatial=1, warmup=2,
             rays=48, samplingSeed=77, outputs=["png", "exr", "wav"],
             passes=["objectId", "motion"], subjects=["marker"])
TARGET = [4.135, 1.55, 4]
MARKER = [4.73, 1.63, 4.283]


def curve(*pairs):
    return {"keys":[dict(frame=f, value=v) for f, v in pairs]}


def install(c, project):
    c("project.create", path=str(project), template="blank", requestKey=key())
    opened = c("session.open", project=str(project), requestKey=key())
    c.session = opened["session"]
    ops = [
        dict(op="game.set", field="play", value=dict(state={})),
        dict(op="script.set", id="game", source="""
function step(f) {
  return {actors:{hero:{translation:[4+f.tick*.027,1.55,4]}},
    camera:{eye:[4,1.55,9.6],target:[4,1.55,4],fov:44}}
}
return {step}"""),
        dict(op="terrain.configure", value=dict(form="flat", water="dry")),
    ]
    def box(name, at, size, color, bevel=.013):
        visual = dict(kind="box", size=size, color=color, bevel=bevel)
        ops.append(dict(op="create", id=name, at=at, components=dict(Visual=visual)))
    def sphere(name, at, diameter, color, moving=False):
        parts = dict(Visual=dict(kind="sphere", color=color, size=[diameter]*3, segments=36))
        if moving:
            parts["Driver"] = {}
        ops.append(dict(op="create", id=name, at=at, components=parts))

    # An intentionally asymmetric dial. The yellow marker is measured from its
    # integer object channel and tracked independently of all film metadata.
    sphere("hero", [4, 1.55, 4], .36, "#cc5730", True)
    sphere("marker", MARKER, .194, "#fbd254")
    box("slate", [4.135, 1.245, 4], [5, .24, 4], "#172f40")
    box("lead", [4.135, 1.42, 3.6], [.064, .07, .53], "#f2dbb0")
    box("bar", [3.74, 1.43, 4], [.48, .06, .073], "#ed9850")
    for i in range(12):
        x, z = math.sin(i*math.pi/6), -math.cos(i*math.pi/6)
        sphere(f"dot{i}", [4.135+x*.78, 1.42, 4+z*.78], .093 if i%3==0 else .048,
               "#efaf57" if i%3==0 else "#78c2ae")
    ops.append(dict(op="create", id="glow", at=[3.2, 3.5, 3.2],
                    components=dict(Light=dict(color="#ffdfaa", lumens=130, radius=5))))
    revision = c("scene.patch", base=opened["revision"], ops=ops, requestKey=key())["revision"]
    job = await_build(c, c("build.create", revision=revision, requestKey=key()), 600)
    assert job["state"] == "succeeded", str(job)[:800]
    build = job["result"]["build"]
    assert c("build.verify", build=build)["verified"] > 0
    return dict(build=build, revision=revision)


def overhead(control=None):
    shot = dict(id="overhead", range=[0,7], startTick=5, speed=0, muteEvents=True,
                lookAt="hero", focusOn="hero", tracks=dict(
                    eye=curve((0,[4.045,4.55,4]), (6,[4.225,4.55,4])),
                    focalMm=36, aperture=2.8))
    if control is not None:
        shot["stabilization"] = deepcopy(control)
    cue = dict(gain=.46, range=20, layers=[
        dict(wave="sine", hz=480, end=480, duration=.28, gain=.32, attack=.001)])
    return dict(version=1, title="Crossing the pole", aspect=[8,5], fps=[24,1],
                shutter=360, shots=[shot], audio=dict(cues=dict(note=cue)),
                cues=[dict(frame=0, cue="note", at=[10.135,4.55,4])])


def plan(c, pin, seq, options=SMALL):
    return c("film.plan", **pin, sequence=seq, **options, requestKey=key())


def trace(c, pin, seq, frames=None):
    selected = dict(frames=frames) if frames else dict(range=[0,seq["shots"][-1]["range"][1]])
    return c("sequence.sample", **pin, sequence=seq, **selected, width=320, height=200,
             subjects=["marker"], measures=["trajectory", "composition"])["rows"]


def path_stats(rows):
    lenses = [r["views"][0] for r in rows]
    speeds = [v["trajectory"].get("angularSpeedRadiansPerSecond") or 0 for v in lenses]
    return dict(angularRadSec=speeds, peakRadSec=max(speeds),
                cameras=[v["camera"].get("stabilization") for v in lenses])


def damp(c, pin, control=None, reverse=False):
    shot = dict(id="dolly", range=[0,12], startTick=32 if reverse else 1, dampingFrames=4,
                follow="hero", lookAt="hero", tracks=dict(eye=[0,.6,5]))
    # The exposure eye is jittered over the entrance pupil, even with one
    # spatial sample. A dark camera-relative fixture samples its centre.
    shot["lights"] = dict(origin=dict(cameraRelative=True,tracks=dict(
        position=[0,0,0],lumens=0,radius=1)))
    if reverse:
        shot.update(speed=-1, muteEvents=True)
    if control:
        shot["stabilization"] = control
    seq = dict(version=1, aspect=[8,5], fps=[24,1], shutter=360, shots=[shot])
    pin = plan(c, pin, seq, dict(width=320, height=200, outputs=["png"], temporal=16, spatial=1))
    samples = []
    for f in range(12):
        frame = c("film.schedule", plan=pin["id"], frame=f, limit=16)
        assert len(frame["rows"]) == 16
        samples.extend([r["camera"]["filmLights"][0]["position"][0] for r in frame["rows"]])
    steps = [(b-a)*(-1 if reverse else 1) for a,b in zip(samples,samples[1:])]
    assert min(steps) > 0 if control else min(steps) < -.02
    if control:
        assert .00420 < max(steps) < .00423
    return dict(plan=pin["id"], exposures=len(samples), minStep=min(steps),
                maxStep=max(steps), reversals=sum(d<0 for d in steps))


def deliver(c, project, p):
    folder = project/p["root"]
    if not (folder/"manifest.json").is_file():
        print("Rendering", p["id"], flush=True)
        job = await_build(c, c("film.render", plan=p["id"], requestKey=key()), 900)
        assert job["state"] == "succeeded", str(job)[:1400]
    assert c("film.verify", plan=p["id"])["valid"]
    replay = c("film.replay", plan=p["id"], limit=0)
    assert replay["valid"] and replay["matchesPlan"] and replay["matchesLedger"]
    return folder


def stereo(c, p, folder):
    meter = c("film.audio", plan=p["id"], view="frames")
    wave = folder/"mix.wav"
    assert digest(wave) == meter["sha256"]
    pcm = wave.read_bytes()[44:]
    assert meter["samples"] == len(pcm)//4 == 14000 and meter["maxDriftSamples"] == 0
    levels = []
    for f in range(7):
        start = 4*(2000*f+400)
        pairs = list(struct.iter_unpack("<hh", pcm[start:start+4*700]))
        left, right = [math.sqrt(sum(v*v for v in ch)/len(ch)) for ch in zip(*pairs)]
        assert left+right > 15, (left,right)
        levels.append(round((right-left)/(left+right),5))
    return dict(listener=meter["listenerHash"], pcm=sha256(pcm).hexdigest(),
                samples=meter["samples"], pan=levels, peakToPeak=max(levels)-min(levels))

def observe(c, p, folder, i, w, h):
    ids = json.loads((folder/"ids.json").read_text())
    [tag] = [int(k) for k,v in ids["objects"].items() if v == "marker"]
    row = json.loads((folder/f"frames/{i:06}.json").read_text())
    stamp = c("film.schedule", plan=p["id"], frame=i)
    assert stamp["matchesReceipt"]
    hashes = {}
    def plane(channel):
        file = f"passes/{channel}/{i:06}.exr"
        hashes[channel] = digest(folder/file)
        assert hashes[channel] == row["files"][file]["sha256"]
        return read_exr(folder/file, w, h, i, channel, canonical=True)
    mask = [j for j,v in enumerate(plane("objectId")["ID"]) if v == tag]
    assert len(mask) > 100
    center = [sum(j%w+.5 for j in mask)/len(mask), sum(j//w+.5 for j in mask)/len(mask)]
    motion = plane("motion")
    travel = [statistics.median(motion[k][j] for j in mask) for k in "XY"]
    [marker] = row["sample"]["views"][0]["subjects"]
    assert marker["id"] == "marker"
    return dict(frame=i, schedule=stamp["schedule"], center=center, pixels=len(mask),
                projectionError=math.dist(center,marker["anchorPx"]),
                motion=travel, exr=hashes, beauty=digest(folder/f"exr/{i:06}.exr"),
                png=digest(folder/f"png/{i:06}.png"))


def compare_motion(c, project, pin, current, headless):
    seq = overhead(CONTROL if current else None)
    t = path_stats(trace(c, pin, seq))
    assert t["peakRadSec"] < .241 if current else t["peakRadSec"] > 37.
    p = plan(c, pin, seq)
    out = dict(plan=p["id"], take=p["take"], state=p["stateHash"], path=t,
               damping=damp(c, pin, CONTROL if current else None))
    if not headless:
        folder = deliver(c, project, p)
        out["stereo"] = stereo(c, p, folder)
        frames = [observe(c, p, folder, i, 320, 200) for i in range(7)]
        peak = max(math.dist(a["center"], b["center"]) for a,b in zip(frames,frames[1:]))
        out.update(peakStepPixels=peak, frames=frames)
        assert peak < 1 if current else peak > 70, peak
    return out



def omissions_and_errors(c, pin):
    bad = []
    def reject(seq, reason):
        try:
            c("sequence.validate", **pin, sequence=seq)
        except RuntimeError as exc:
            assert reason.lower() in str(exc).lower(), exc
            bad.append(reason)
        else:
            raise AssertionError(("accepted", seq))
    for ctl, why in [(dict(CONTROL, version=2), "version"), (dict(CONTROL, up=[0]*3), "nonzero"),
                     (dict(CONTROL, mode="random"), "unknown variant"),
                     (dict(CONTROL, inertia=0), "unknown field")]:
        reject(overhead(ctl), why)
    seq = overhead(dict(version=1, mode="worldUp"))
    reject(seq, "parallel")
    s = seq["shots"][0]
    s.pop("lookAt")
    s.update(stabilization=CONTROL)
    s["tracks"] = dict(eye=[0,4,0], rotation=[0,0,0,1])
    reject(seq, "rotation")
    s["tracks"] = dict(eye=[0,4,0], target=curve((0,[0,3,0]), (1,[0,5,0])))
    reject(seq, "reversal")
    return len(bad)


def horizon(c, pin):
    seq = overhead(CONTROL)
    first = seq["shots"][0]
    first["tracks"].update(roll=curve((0,0), (6,.34)))
    first["lights"] = dict(key=dict(cameraRelative=True, tracks=dict(
        position=[.3,.2,1.7], lumens=40, radius=5)))
    first["framing"] = dict(subjects=["hero","marker"], safe=[.2,.15,.8,.85],
                            offsets=[1,1,1], dampingFrames=3)
    # Different seed on the next shot. A repeated request must not carry
    # either the bank angle or accumulated right vector through a cut.
    second = dict(id="reset", range=[7,10], startTick=5, speed=0, muteEvents=True,
                  lookAt="hero", stabilization=dict(CONTROL, up=[0,0,1]),
                  tracks=dict(eye=[4.135,4.55,4]))
    seq["shots"].append(second)
    rows = trace(c, pin, seq)
    shuffled = [9,1,0,5,6,7,8,0,9,5]
    assert [rows[i]["views"] for i in shuffled] == [r["views"] for r in trace(c,pin,seq,shuffled)]
    residual = []
    for row in rows:
        i = row["frame"]
        view = row["views"][0]
        cam = view["camera"]
        axes = cam["stabilization"]
        right, up = axes["right"], axes["up"]
        assert abs(math.hypot(*up)-1) < 1e-12 and abs(math.hypot(*right)-1) < 1e-12
        assert abs(sum(a*b for a,b in zip(right,up))) < 1e-12
        if i >= 7:
            assert right[0] < -.999999 and up[2] > .999999
            assert view["cut"] == (i == 7)
            continue
        assert cam["framing"]["feasible"]
        assert abs(right[2] + math.sin(.34*i/6)) < 1e-8
        assert abs(up[2] + math.cos(.34*i/6)) < 1e-8
        direction = [b-a for a,b in zip(cam["eye"],cam["target"])]
        axis = [.3*r+.2*u+1.7*f/math.hypot(*direction) for r,u,f in zip(right,up,direction)]
        expected = [e+x for e,x in zip(cam["eye"],axis)]
        [lamp] = cam["lighting"]["filmLights"]
        residual.append(math.dist(lamp["position"], expected))
    assert max(residual) < 1e-5
    # Tilted fixed up, no transport prehistory. A vertical view is legal
    # when an explicit horizontal world reference is available.
    fixed = overhead(dict(CONTROL,mode="worldUp"))
    for r in trace(c,pin,fixed):
        u = r["views"][0]["camera"]["stabilization"]["up"]
        assert math.dist(u,[0,0,-1]) < 1e-12
    opts = dict(width=320,height=200,outputs=["png"],frames=[3,7],spatial=2,temporal=5)
    p = plan(c,pin,seq,opts)
    for i,sign in [(3,-1),(7,1)]:
        s = c("film.schedule", plan=p["id"],frame=i)
        assert len(s["rows"]) == 10
        for row in s["rows"]:
            assert sign*row["camera"]["filmUp"][2] > .92
    return dict(seeks=shuffled, plan=p["id"], bank=.34, cut=7,
                maxLightErrorMeters=max(residual), worldUp="fixed")


def psych(c,pin):
    args = dict(pin, center=TARGET)
    script = root/"examples/programs/cinema-motion.psy"
    report = c("script.run", source=script.read_text(), input=args, requestKey=key())["result"]
    assert max(v["speed"] or 0 for v in report["poses"]) < 1
    assert min(-v["up"][2] for v in report["poses"]) > .99
    schedule = c("film.schedule", plan=report["plan"], frame=11)
    assert schedule["rows"][0]["camera"]["filmUp"][2] < -.99
    direct = c("film.direct", **pin, action="estimate", duration=.25, stabilization=CONTROL,
               camera=dict(eye=[0,3,0], target=[0,0,0]), resolution=[320,200], requestKey=key())
    one = c("film.schedule", plan=direct["plan"],frame=0)
    assert one["rows"][0]["camera"]["filmUp"] == [0,0,-1]
    description = subprocess.run([c.binary,"describe","film.direct"], env=c.env,
                                 capture_output=True, text=True, check=True)
    assert "worldUp" in description.stdout and "transport" in description.stdout
    report.update(single=direct["plan"], schema=True)
    return report


def detail(c, project, pin, regular):
    # Compare full high-resolution playback to a random access rerender of
    # frame 3 with an odd readback stripe. Histories and shutters must agree.
    w, h = 1280, 800
    fmt = dict(SMALL, width=w,height=h, outputs=["png","exr"],
               temporal=8, spatial=2, warmup=4, rays=64)
    seq = overhead(CONTROL)
    pair = plan(c, pin, seq, dict(fmt,frames=[2,3], tileSize=128))
    single = plan(c, pin, seq, dict(fmt,frames=[3], tileSize=41))
    both, one = [deliver(c, project, x) for x in (pair,single)]
    opt = c("film.compare", left=regular["plan"],right=pair["id"],frames=[2,3],mode="pose")
    assert opt["match"], opt
    pixels = c("film.compare", left=pair["id"],right=single["id"],frames=[3],mode="pixels")
    assert pixels["match"], pixels
    checks = pixels["rows"][0]["channels"]
    assert all(checks[k]["sameSchedule"] for k in checks)
    frame = observe(c, single, one, 3, w, h)
    assert math.dist(frame["center"],[4*v for v in regular["frames"][3]["center"]]) < .9
    assert math.dist(frame["motion"],[4*v for v in regular["frames"][3]["motion"]]) < .06
    assert frame["pixels"] > 3500
    return dict(width=w, height=h, sequence=pair["id"], seek=single["id"],
                fullToQuarterPose=opt["match"], stripes=[128,41], frame=frame,
                equalFiles={k:d["equalFiles"] for k,d in checks.items()},
                matches={k:d["match"] for k,d in checks.items()})



def level_cuts(binary, out):
    # Use the engine's two-room fixture in a fresh project. This repeats the
    # same room at tick eight. Comparing room names alone misses that cut.
    c = Client(binary, out/"state")
    fixture = out/"rooms.json"
    if not fixture.exists():
        project = out/"rooms"
        c("project.create",path=str(project),template="blank",requestKey=key())
        session = c("session.open",project=str(project),requestKey=key())
        c.session = session["session"]
        source = (root/"tests/fixtures/cinema-levels.psy").read_text()
        r = c("script.run",source=source,input=dict(base=session["revision"]),requestKey=key())["result"]
        fixture.write_text(json.dumps(dict(revision=r["revision"],session=c.session)))
    saved = json.loads(fixture.read_text())
    c.session = saved["session"]
    moves = ((0,[2,1,2]),(4,[-1,2.8,1.3]),(8,[-1,.4,3]),(12,[1.2,-1.1,1.8]),(15,[1.1,.7,2]))
    shots = []
    for i in range(2):
        eye = curve(*[(k+16*i, value) for k,value in moves])
        shots.append(dict(id="fwd" if not i else "rev", range=[16*i,16*(i+1)],
                          startTick=17 if i else 1, speed=-1 if i else 1, muteEvents=True,
                          follow="witness",lookAt="witness",dampingFrames=3,tracks=dict(eye=eye)))
    def sample(mode):
        for shot in shots:
            shot["stabilization"] = dict(version=1,mode=mode)
        seq = dict(version=1,aspect=[8,5],fps=[60,1],shots=shots)
        result = c("sequence.sample",revision=saved["revision"],sequence=seq,
                   range=[0,32],width=320,height=200,measures=["trajectory"])
        return result.get("rows") or c("artifact.read",id=result["artifact"])["data"]["rows"]
    starts, lift = [], []
    for a,b in zip(sample("transport"), sample("worldUp")):
        x, y = a["views"][0], b["views"][0]
        cam = x["camera"]
        assert x["cut"] == y["cut"] == x["trajectory"]["discontinuity"]
        error = math.dist(cam["stabilization"]["up"],y["camera"]["stabilization"]["up"])
        if x["cut"]:
            assert error < 1e-10, (a["frame"],cam,error)
            starts.append(cam["levelSince"])
        else:
            lift.append(error)
        at = [.42 if cam["level"] == "azure" else -.42, 1.7, -.62]
        assert math.dist(cam["target"],at) < 1e-5, (a["frame"],cam["target"],at)
    assert starts == [0,4,8,13,13,8,4,0] and max(lift) > .12, (starts,lift)
    return dict(entries=starts, maxUpOffset=max(lift), samples=32)


def native_pan(binary, out):
    # Independent native graph mix and the browser panner must agree for
    # seedless legacy views, rolled axes and opt-in overhead moves.
    c = Client(binary, out/"state")
    fixture = out/"listener.json"
    if not fixture.exists():
        project = out/"listener"
        c("project.create", path=str(project), template="blank", requestKey=key())
        session = c("session.open",project=str(project),requestKey=key())
        c.session = session["session"]
        tone = dict(duration=.1, nodes=[dict(id="sine", type="oscillator", hz=334)])
        op = dict(op="game.set",field="play",value=dict(state={},audio=dict(graphs=dict(note=tone))))
        r = c("scene.patch",base=session["revision"],ops=[op],requestKey=key())
        fixture.write_text(json.dumps(dict(revision=r["revision"],session=c.session)))
    saved = json.loads(fixture.read_text())
    c.session = saved["session"]
    poses = [dict(eye=[0,0,0],target=[0,-1,0],sample=0, **extra)
             for extra in ({},dict(up=[0,0,-1]),dict(up=[0,0,1]),dict(up=[0,0,1],roll=math.pi/2))]
    def render(camera):
        mix = dict(listeners=[camera],samples=4800,loops=False,
                   events=[dict(cue="note",sample=0,at=[1,0,0])])
        return c("audio.render",revision=saved["revision"],mix=mix,requestKey=key())
    native = [render(cam)["report"]["voices"][0]["initialPan"] for cam in poses]
    for up in ([0,0,0],[0,1,0]):
        try:
            render(dict(poses[0],up=up))
        except RuntimeError as e:
            assert "listener up" in str(e),e
        else:
            raise AssertionError("accepted invalid up vector")
    js = """import {spatial} from './web/audio.mjs';
const poses=JSON.parse(process.argv[1]);
console.log(JSON.stringify(poses.map(c=>spatial([1,0,0],c).pan)));"""
    jsout = subprocess.run(["node","--input-type=module","-e",js,json.dumps(poses)],
                           cwd=root,capture_output=True,text=True,check=True)
    pan = json.loads(jsout.stdout)
    assert math.dist(native,[.97,.97,-.97,0]) < 1e-6 and math.dist(native,pan) < 1e-6
    return dict(native=native,web=pan,rejected=2)



def sustained(c, project, pin):
    # This path uses the WebAssembly graph stream instead of a browser
    # StereoPannerNode. Keep device playback disabled on both.
    seq = overhead(CONTROL)
    seq["audio"] = dict(reverb=0, graphs=dict(note=dict(
        continuous=True, bus="effects", nodes=[
            dict(id="tone",type="oscillator",hz=480),
            dict(id="amp",type="gain",input="tone",gain=.2)])))
    p = plan(c,pin,seq,dict(width=160,height=100,outputs=["png","wav"],
                            temporal=1,spatial=1,warmup=1,rays=16))
    folder = deliver(c,project,p)
    meter = stereo(c,p,folder)
    graph = json.loads((folder/"mix.json").read_text())["mix"]["master"]["continuous"]
    voice = graph["state"]
    assert graph["ready"] and voice["starts"] == 1 and voice["dropped"] == 0
    assert voice["active"][0]["age"] == 14000
    assert min(meter["pan"]) > .95 and meter["peakToPeak"] < .001
    return dict(plan=p["id"], graphAge=voice["active"][0]["age"], **meter)


def legacy_player(c, pin, path):
    prior = c.env.get("ENGINE_CINEMA_CLIENT")
    try:
        c.env["ENGINE_CINEMA_CLIENT"] = str(path.resolve())
        plan(c,pin,overhead(CONTROL))
    except RuntimeError as e:
        assert "filmStabilizationVersion" in str(e),e
        return dict(rejected=True, player=digest(path/"player_bg.wasm"))
    finally:
        if prior:
            c.env["ENGINE_CINEMA_CLIENT"] = prior
        else:
            c.env.pop("ENGINE_CINEMA_CLIENT",None)
    raise AssertionError("old renderer accepted a stabilized shot")


def run(args):
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    project = out/"project"
    assert project.resolve().is_relative_to(out) and not project.is_relative_to(root/"examples")
    c = Client(args.engine.resolve(), out/"state")
    setup = out/"setup.json"
    if not setup.exists():
        setup.write_text(json.dumps(dict(pin=install(c,project), session=c.session)))
    fixture = json.loads(setup.read_text())
    pin, c.session = fixture["pin"], fixture["session"]
    base = compare_motion(c, project, pin, False, args.headless)
    report = dict(engine=digest(c.binary), build=pin["build"], legacy=base)
    old = out/"baseline.json"
    if args.baseline_only:
        old.write_text(json.dumps(report, indent=2)+"\n")
        print("Pinned", old, flush=True)
        return
    if old.exists():
        pinned = json.loads(old.read_text())
        assert pinned["build"] == report["build"]
        prior = pinned["legacy"]
        for k in ("path","take","state"):
            assert prior[k] == base[k]
        if not args.headless:
            assert prior["stereo"] == base["stereo"]
            assert [f["schedule"] for f in prior["frames"]] == [f["schedule"] for f in base["frames"]]
        report["pinned"] = dict(engine=pinned["engine"], plan=prior["plan"], listenerAndPcmExact=not args.headless)
        if not args.headless:
            report["pinned"]["equalFrames"] = {
                channel:sum(a[channel]==b[channel] for a,b in zip(prior["frames"],base["frames"]))
                for channel in ("beauty","exr","png","schedule")
            }
    if args.legacy_player:
        report["legacyPlayer"] = legacy_player(c,pin,args.legacy_player)
    report["rejected"] = omissions_and_errors(c,pin)
    report["controls"] = horizon(c,pin)
    report["psychoscript"] = psych(c,pin)
    report["listeners"] = native_pan(c.binary,out)
    report["levelCuts"] = level_cuts(c.binary,out)
    report["transport"] = compare_motion(c, project, pin, True, args.headless)
    assert base["take"] == report["transport"]["take"]
    report["reverse"] = damp(c, pin, CONTROL, True)
    file = out/"motion.json"
    file.write_text(json.dumps(report, indent=2)+"\n")
    if not args.headless:
        fixed = report["transport"]
        assert fixed["stereo"]["peakToPeak"] < .05 and min(fixed["stereo"]["pan"]) > .75
        assert base["stereo"]["peakToPeak"] > .65
        assert max(f["projectionError"] for f in fixed["frames"]) < .3
        assert max(f["projectionError"] for f in base["frames"]) > 85
        steps = [f["motion"] for f in fixed["frames"]]
        assert max(math.hypot(*s) for s in steps) < .25
        assert max(math.hypot(*f["motion"]) for f in base["frames"]) > 90
        report["graph"] = sustained(c,project,pin)
        assert report["graph"]["listener"] == fixed["stereo"]["listener"]
        if not args.no_detail:
            report["detail"] = detail(c,project,pin,fixed)
        file.write_text(json.dumps(report, indent=2)+"\n")
    print("Passed", file, flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--engine", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--baseline-only", action="store_true")
    ap.add_argument("--headless", action="store_true")
    ap.add_argument("--no-detail", action="store_true")
    ap.add_argument("--legacy-player", type=Path)
    run(ap.parse_args())
