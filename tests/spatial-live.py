"""Live play under graphMix.spatial: the player's stream places finite clips and a probe beside the game measures occlusion."""
import json
import math
from engine_fixture import fixture

# Six static slabs enclose the boxed source, clear of the 0.5 m the rays skip at each end.
SHELL = [("x", [1.5, 0, 0], [0.1, 1.6, 1.6]), ("y", [0, 1.5, 0], [1.6, 0.1, 1.6]), ("z", [0, 0, 1.5], [1.6, 1.6, 0.1])]
AUDIO = {
    "reverb": 0,
    "graphs": {
        "hiss": {"duration": 0.3, "gain": 0.15, "fade": 0.005, "nodes": [{"id": "n", "type": "noise", "seed": 3}]},
        "hum": {"continuous": True, "gain": 0.3, "nodes": [{"id": "n", "type": "oscillator", "hz": 330}]},
    },
    "graphMix": {"spatial": {
        "distance": {"model": "linear", "min": 1, "max": 10000, "rolloff": 0}, "air": 0,
        "occlusion": {"default": {"transmission": 0.2, "lowpass": 1000}}}},
}
# One clip behind the shell, one mirrored across the view in the open, one to
# the listener's right, a game event that play.audio.events maps to a clip
# behind the shell, then a sustained voice behind the shell.
TICKS = {"boxed": 30, "open": 80, "side": 130, "knock": 180, "hum": 230, "stop": 280, "end": 295}
SCRIPT = """
function step(f) {
  if (f.tick === %(boxed)d) f.sound("hiss", {id:"boxed", at:BOXED})
  if (f.tick === %(open)d) f.sound("hiss", {id:"open", at:OPEN})
  if (f.tick === %(side)d) f.sound("hiss", {id:"side", at:SIDE})
  if (f.tick === %(knock)d) f.event("knock")
  if (f.tick === %(hum)d) f.sound("hum", {instance:"h", at:BOXED})
  if (f.tick === %(stop)d) f.stopSound("h")
}
return {step}
""" % TICKS


def check(project, browser):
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
    spots = {"BOXED": place(9*math.cos(a), 9*math.sin(a)), "OPEN": place(9*math.cos(a), -9*math.sin(a)), "SIDE": place(0, 7)}
    source = "".join("const %s=%s\n" % (k, json.dumps(v)) for k, v in spots.items())+SCRIPT
    ops = [{"op": "script.set", "id": "game", "source": source},
           {"op": "game.set", "field": "play.audio", "value": {**AUDIO, "events": {"game.knock": {"cue": "hiss", "at": spots["BOXED"]}}}}]
    for name, offset, half in SHELL:
        for sign in (-1, 1):
            at = [spots["BOXED"][i]+sign*offset[i] for i in range(3)]
            ops.append({"op": "create", "id": "slab-"+name+("a" if sign < 0 else "b"), "at": at, "components": {
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": half}}}})
    rev = call("scene.patch", base=rev, ops=ops, requestKey="game")["revision"]
    assert call("audio.inspect", revision=rev)["verdict"] == "pass"

    # The deterministic take of the same game is the reference for what live play should measure.
    run = call("run.start", revision=rev, seat=0, requestKey="play")["run"]
    call("run.step", run=run, expectedTick=0, ticks=TICKS["end"], requestKey="advance")
    after = call("play.inspect", run=run)["camera"]
    assert after["eye"] == eye and after["target"] == target, (camera, after)
    take = call("audio.render", run=run, mix={"loops": False}, requestKey="take")
    voices = {v["id"]: v["spatial"] for v in take["report"]["voices"] if v.get("spatial") and v.get("id")}
    assert 0.04-1e-4 <= voices["boxed"]["transmission"] <= 0.2+1e-4, voices
    assert voices["open"]["transmission"] == voices["side"]["transmission"] == 1, voices
    knock = [v for k, v in voices.items() if k not in ("boxed", "open", "side")]
    assert len(knock) == 1 and 0.04-1e-4 <= knock[0]["transmission"] <= 0.2+1e-4, voices
    report = {"eye": eye, "spots": spots, "take": {k: v["transmission"] for k, v in voices.items()}}

    if project.client:
        project.export(rev)
        if browser:
            ref = project.temp/"spatial-live.json"
            ref.write_text(json.dumps({"build": project.build, "ticks": TICKS, "eye": eye, "target": target, **spots}))
            report["browser"] = json.loads(project.node("spatial-live.mjs", project.base, ref, project.dist).splitlines()[-1])
            report["network"] = network(project)
    print(json.dumps(report))


def network(project):
    """The same game in a local room, joined from the browser's network page."""
    call = project.call
    room = call("network.open", build=project.build, seats=[{}], requestKey="room")
    net = room["network"]
    try:
        call("network.join", network=net, client="ear", seat=0, handshake=room["handshake"], requestKey="join")
        call("network.export", network=net, path="dist/room", requestKey="room-export")
        host = call("network.listen", network=net, clients=["ear"], package="dist/room", ttlSeconds=180, requestKey="listen")
        ref = project.temp/"spatial-network.json"
        ref.write_text(json.dumps({"url": host["url"], "invitation": host["invitations"]["ear"], "engine": str(project.binary),
                                   "session": project.session, "network": net, "listener": host["listener"], "ticks": TICKS}))
        return json.loads(project.node("spatial-network.mjs", ref).splitlines()[-1])
    finally:
        call("network.close", network=net, requestKey="close")


if __name__ == "__main__":
    with fixture("spatial-live") as args:
        check(*args)
