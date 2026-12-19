"""Render a recorded run with graphMix.spatial: the replay measures occlusion against colliders."""
import json
from engine_fixture import fixture

BOXED, OPEN = [20, 3, 0], [20, 3, 9]
# Six static slabs enclose BOXED, clear of the 0.5 m the rays skip at each end.
SHELL = [("x", [1.5, 0, 0], [0.1, 1.6, 1.6]), ("y", [0, 1.5, 0], [1.6, 0.1, 1.6]), ("z", [0, 0, 1.5], [1.6, 1.6, 0.1])]
AUDIO = {
    "reverb": 0,
    "graphs": {"hiss": {"duration": 0.5, "gain": 0.5, "fade": 0, "nodes": [{"id": "n", "type": "noise", "seed": 3}]},
               "hum": {"continuous": True, "gain": 0.3, "nodes": [{"id": "n", "type": "oscillator", "hz": 330}]}},
    "graphMix": {"spatial": {
        "distance": {"model": "linear", "min": 1, "max": 10000, "rolloff": 0}, "air": 0, "panning": "pan",
        "occlusion": {"default": {"transmission": 0.2, "lowpass": 1000}}}},
}
SCRIPT = """
function step(f) {
  if (f.tick === 2) {
    f.sound("hiss", {id:"boxed", at:%s})
    f.sound("hiss", {id:"open", at:%s})
    f.sound("hum", {instance:"m", at:%s})
  }
  if (f.tick === 10) f.moveSound("m", %s)
}
return {step}
""" % (json.dumps(BOXED), json.dumps(OPEN), json.dumps(OPEN), json.dumps(BOXED))


def crosses_shell(eye, to):
    """Slab test of the segment against the shell's outer box."""
    t0, t1 = 0.0, 1.0
    for axis in range(3):
        lo, hi = BOXED[axis]-1.6, BOXED[axis]+1.6
        d = to[axis]-eye[axis]
        if abs(d) < 1e-9:
            if not lo <= eye[axis] <= hi:
                return False
            continue
        a, b = sorted(((lo-eye[axis])/d, (hi-eye[axis])/d))
        t0, t1 = max(t0, a), min(t1, b)
    return t0 <= t1


def check(project, browser):
    call = project.call
    ops = [
        {"op": "game.set", "field": "play", "value": {"state": {}, "sdk": {"version": 1},
                                                      "controls": {"move": False, "actions": []}, "audio": AUDIO}},
        {"op": "game.set", "field": "environment.vegetation", "value": 0},
        {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
        {"op": "script.set", "id": "game", "source": SCRIPT},
    ]
    for name, offset, half in SHELL:
        for sign in (-1, 1):
            at = [BOXED[i]+sign*offset[i] for i in range(3)]
            ops.append({"op": "create", "id": "slab-"+name+("a" if sign < 0 else "b"), "at": at, "components": {
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": half}}}})
    rev = call("scene.patch", base=call("session.attach")["revision"], ops=ops, requestKey="game")["revision"]
    assert call("audio.inspect", revision=rev)["verdict"] == "pass"

    run = call("run.start", revision=rev, seat=0, requestKey="play")["run"]
    call("run.step", run=run, expectedTick=0, ticks=40, requestKey="advance")
    take = call("audio.render", run=run, mix={"loops": False}, requestKey="take")
    assert take == call("audio.render", run=run, mix={"loops": False}, requestKey="take")
    source, report = take["source"], take["report"]
    probe = source["acoustics"]
    assert probe["voices"] == 3 and probe["rows"] == probe["probes"] > 20, probe
    assert 0 < probe["peakRaysPerTick"] <= probe["budget"] == 96 and probe["rays"] >= 5*probe["probes"], probe
    voices = {v["id"]: v for v in report["voices"]}
    boxed, free = voices["boxed"]["spatial"], voices["open"]["spatial"]
    # Every ray to the boxed source crosses the shell: one slab, or two at an edge.
    assert 0.2*0.2-1e-4 <= boxed["transmission"] <= 0.2+1e-4, boxed
    eye = call("play.inspect", run=run)["camera"]["eye"]
    hidden = crosses_shell(eye, OPEN)
    assert hidden or free["transmission"] == 1, (eye, free)
    assert boxed["attenuation"] == free["attenuation"] == 1
    # The sustained voice starts beside the open clip and moveSound carries it into the shell.
    moved = next(v for v in report["continuous"]["active"] if v["instance"] == "m")["obstruction"]
    # Half a second later the glide toward the shell's 1 kHz corner (smoothMs 90) is nearly done.
    assert 0.2*0.2-1e-4 <= moved[0] <= 0.2+1e-4 and moved[1] < 1200, moved

    # The same take with occlusion off is the unobstructed reference.
    AUDIO["graphMix"]["spatial"]["occlusion"]["enabled"] = False
    plain = call("scene.patch", base=rev, requestKey="plain",
                 ops=[{"op": "game.set", "field": "play.audio", "value": AUDIO}])["revision"]
    run2 = call("run.start", revision=plain, seat=0, requestKey="play-plain")["run"]
    call("run.step", run=run2, expectedTick=0, ticks=40, requestKey="advance-plain")
    clear = call("audio.render", run=run2, mix={"loops": False}, requestKey="take-plain")
    assert "acoustics" not in clear["source"], clear["source"]
    assert all(v["spatial"]["transmission"] == 1 for v in clear["report"]["voices"])
    assert clear["report"]["digest"] != report["digest"]
    assert report["peak"] < clear["report"]["peak"], (report["peak"], clear["report"]["peak"])
    print(json.dumps(dict(probe=probe, eye=eye, boxed=boxed["transmission"], open=free["transmission"], moved=moved[0],
                          openHidden=hidden, peak=[report["peak"], clear["report"]["peak"]])))


if __name__ == "__main__":
    with fixture("spatial-audio") as args:
        check(*args)
