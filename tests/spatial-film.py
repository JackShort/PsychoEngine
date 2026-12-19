"""Film under graphMix.spatial: the film clock measures a boxed-in source against its take, and the master hears it obstructed."""
import json
import math
import struct
from engine_fixture import ROOT, fixture

# Six static slabs enclose the boxed source, clear of the 0.5 m the rays skip at each end.
SHELL = [("x", [1.5, 0, 0], [0.1, 1.6, 1.6]), ("y", [0, 1.5, 0], [1.6, 0.1, 1.6]), ("z", [0, 0, 1.5], [1.6, 1.6, 0.1])]
SPATIAL = {"distance": {"model": "linear", "min": 1, "max": 10000, "rolloff": 0}, "air": 0,
           "occlusion": {"default": {"transmission": 0.2, "lowpass": 1000}}}
AUDIO = {
    "reverb": 0,
    "graphs": {"hiss": {"duration": 0.3, "gain": 0.15, "fade": 0.005, "nodes": [{"id": "n", "type": "noise", "seed": 3}]}},
    "graphMix": {"spatial": SPATIAL},
}
OFF = {"graphMix": {"spatial": {**SPATIAL, "occlusion": {**SPATIAL["occlusion"], "enabled": False}}}}
# The boxed clip and its mirror image in the open, then a second shot that
# cuts back in the take and hears both again, then a reverse shot that one
# forward replay cannot measure.
TICKS = {"boxed": 20, "open": 40, "end": 70}
SCRIPT = """
function step(f) {
  if (f.tick === %(boxed)d) f.sound("hiss", {id:"boxed", at:BOXED})
  if (f.tick === %(open)d) f.sound("hiss", {id:"open", at:OPEN})
}
return {step}
""" % TICKS
# 10 fps: a frame is 4800 samples and 6 ticks. Shot "again" starts at tick 14
# and the second open clip rings on into shot "back".
CLIPS = {"boxed": 20*800, "open": 40*800, "again": 10*4800+(20-14)*800, "again-open": 10*4800+(40-14)*800}
LENGTH = 15000


def sequence(title, audio=None):
    seq = {"version": 1, "title": title, "fps": [10, 1], "aspect": [16, 9], "shots": [
        {"id": "wide", "camera": "game", "range": [0, 10], "startTick": 0},
        {"id": "again", "camera": "game", "range": [10, 16], "startTick": 14},
        {"id": "back", "camera": "game", "range": [16, 18], "startTick": 50, "speed": -1, "muteEvents": True}]}
    if audio:
        seq["audio"] = audio
    return seq


def master(project, rev, title, audio=None):
    call = project.call
    plan = call("film.plan", build=project.build, revision=rev, sequence=sequence(title, audio), preset="review",
                width=160, height=90, outputs=["png", "wav"], temporal=1, spatial=1, requestKey="plan-"+title.replace(" ", "-"))
    job = call("film.render", plan=plan["id"], requestKey="render-"+title.replace(" ", "-"))
    done = project.wait_job(job["id"])
    assert done["state"] == "succeeded", str(done)[:1400]
    assert call("film.verify", plan=plan["id"])["valid"]
    folder = project.root/plan["root"]
    return (folder/"mix.wav").read_bytes()[44:], json.loads((folder/"mix.json").read_text())


def clip(pcm, start):
    pairs = list(struct.iter_unpack("<hh", pcm[4*start:4*(start+LENGTH)]))
    mono = [l+r for l, r in pairs]
    energy = sum(x*x for x in mono)
    rough = sum((b-a)**2 for a, b in zip(mono, mono[1:]))/max(energy, 1)
    return {"energy": energy, "rough": round(rough, 5), "pcm": pairs}


def author(project):
    """The game: a static camera, a source boxed in by six slabs and its mirror image in the open."""
    call = project.call
    base = [
        {"op": "game.set", "field": "play", "value": {"state": {}, "sdk": {"version": 1},
                                                      "controls": {"move": False, "actions": []}, "audio": AUDIO}},
        {"op": "game.set", "field": "environment.vegetation", "value": 0},
        {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
    ]
    rev = call("scene.patch", base=call("session.attach")["revision"], ops=base, requestKey="stage")["revision"]
    run = call("run.start", revision=rev, seat=0, requestKey="look")["run"]
    call("run.step", run=run, expectedTick=0, ticks=TICKS["end"], requestKey="look-advance")
    camera = call("play.inspect", run=run)["camera"]
    eye, target = camera["eye"], camera["target"]
    # Sources sit level with the eye, mirrored across the vertical plane of the view.
    fx, fz = target[0]-eye[0], target[2]-eye[2]
    n = math.hypot(fx, fz)
    forward, right = [fx/n, 0, fz/n], [-fz/n, 0, fx/n]
    def place(ahead, across):
        return [round(eye[i]+ahead*forward[i]+across*right[i], 4) for i in range(3)]
    a = math.radians(25)
    spots = {"BOXED": place(9*math.cos(a), 9*math.sin(a)), "OPEN": place(9*math.cos(a), -9*math.sin(a))}
    source = "".join("const %s=%s\n" % (k, json.dumps(v)) for k, v in spots.items())+SCRIPT
    ops = [{"op": "script.set", "id": "game", "source": source}]
    for name, offset, half in SHELL:
        for sign in (-1, 1):
            at = [spots["BOXED"][i]+sign*offset[i] for i in range(3)]
            ops.append({"op": "create", "id": "slab-"+name+("a" if sign < 0 else "b"), "at": at, "components": {
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": half}}}})
    rev = call("scene.patch", base=rev, ops=ops, requestKey="game")["revision"]
    assert call("audio.inspect", revision=rev)["verdict"] == "pass"
    return rev, {"eye": eye, "spots": spots}


def check(project, browser):
    rev, report = author(project)
    if not (project.client and browser):
        print(json.dumps(report))
        return
    project.export(rev)
    # Film hashes the mixer's own files, which must not be the fixture's links.
    project.env["ENGINE_HOME"] = str(ROOT)
    heard, ledger = master(project, rev, "occluded")
    again, repeat = master(project, rev, "occluded again")
    clear, plain = master(project, rev, "clear", OFF)
    # Two plans that differ only in title render the same samples.
    assert heard == again and ledger["events"] == repeat["events"] and ledger["occlusion"] == repeat["occlusion"]
    # The clips the stream places are named and measured. Disabled, the input carries neither.
    named = [(e["id"].split("-")[0], e.get("voice")) for e in ledger["events"]]
    assert named == [("wide", "film.v0"), ("wide", "film.v1"), ("again", "film.v2"), ("again", "film.v3")], named
    occlusion = ledger["occlusion"]
    assert occlusion["voices"] == 4 and occlusion["rows"] >= 4 and occlusion["unmeasuredShots"] == ["back"], occlusion
    assert occlusion["peakRaysPerTick"] <= occlusion["budget"] == 96, occlusion
    assert "occlusion" not in plain and not any("voice" in e for e in plain["events"]), plain
    assert [e["sample"] for e in plain["events"]] == list(CLIPS.values()), plain["events"]
    clips = {}
    for name, start in CLIPS.items():
        on, off = clip(heard, start), clip(clear, start)
        clips[name] = {"occluded": {k: v for k, v in on.items() if k != "pcm"},
                       "clear": {k: v for k, v in off.items() if k != "pcm"}}
        if "open" in name:
            # In the open a measurement changes nothing.
            assert on["pcm"] == off["pcm"], clips[name]
        else:
            # Behind the colliders, in either shot, the clip is quieter and duller.
            assert 10*on["energy"] < off["energy"] and on["rough"] < .5*off["rough"], clips[name]
    report.update(occlusion=occlusion, clips=clips,
                  attenuationDb={k: round(10*math.log10(v["clear"]["energy"]/v["occluded"]["energy"]), 2)
                                 for k, v in clips.items() if "open" not in k})
    print(json.dumps(report))


if __name__ == "__main__":
    with fixture("spatial-film") as args:
        check(*args)
