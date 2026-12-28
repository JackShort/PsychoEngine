"""ER-163. Issue linked actor commands once, then inspect ticks and replay on both players."""
import json
import math
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture

SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub ticks: u32 = 0u32
    pub origin: [f32; 3] = [0.0f32; 3]
}

@derive(std.Json)
struct Course {
    curve: [[f32; 3]; 4]
    seconds: f32
    face: str
    spin: [f32; 3]
    hide: bool
}

@derive(std.Json)
struct Muzzle {
    axis: [f32; 3]
    anchor: f32 = 0.2f32
    clearance: f32 = 0.25f32
    sortCenter: f32 = 0.5f32
    sortClearance: f32 = 0.0f32
}

@derive(std.Json)
struct Flicker { amount: f32, rate: f32, sway: f32 }
@derive(std.Json)
struct Glow { flicker: Option<Flicker> }
@derive(std.Json)
struct Launch { flight: Course, billboard: Muzzle, light: Glow }
@derive(std.Json)
struct Hold { hold: bool }
@derive(std.Json)
struct Throw {
    velocity: [f32; 3]
    acceleration: [f32; 3]
    seconds: f32
    hide: bool
}

pub fn step(mut s: State, mut f: pe.Frame) {
    s.ticks = f.tick
    s.origin = f.pose("shell").translation
    if f.tick == 1u32 {
        let fault = (f.input("moveX") * 16.0f32 + 0.5f32).to_u32()
        if fault != 0u32 {
            let message = match fault {
                1u32 => "{\"billboard\":{\"axis\":[0,0,0]}}"
                2u32 => "{\"billboard\":{\"axis\":[1,2,3],\"roll\":0.25}}"
                3u32 => "{\"light\":{\"flicker\":{\"amount\":0.5,\"rate\":61}}}"
                4u32 => "{\"light\":{\"flicker\":{\"amount\":-1,\"rate\":1}}}"
                5u32 => "{\"flight\":{\"seconds\":1}}"
                6u32 => "{\"flight\":{\"velocity\":[1,0,0]}}"
                7u32 => "{\"flight\":{\"velocity\":[1,0,0],\"seconds\":0}}"
                8u32 => "{\"flight\":{\"velocity\":[1,0,0],\"seconds\":1,\"at\":2}}"
                9u32 => "{\"flight\":{\"velocity\":[1000000,0,0],\"seconds\":1}}"
                10u32 => "{\"flight\":{\"velocity\":[1,0,0],\"seconds\":1,\"way\":1}}"
                _ => "{\"flight\":{\"velocity\":[1,0,0],\"seconds\":1}}"
            }
            let change = std.json.Value.parse(message) catch { _ => return }
            if fault == 11u32 { f.change("body", change) } else { f.change("shell", change) }
            return
        }
        f.change("shell", Launch {
            flight: Course {
                curve: [[0.0f32,5.0f32,0.0f32],[3.0f32,5.0f32,4.0f32],
                        [3.0f32,5.0f32,8.0f32],[0.0f32,5.0f32,12.0f32]]
                seconds: 2.0f32, face: "way", spin: [0.0f32,0.0f32,2.0f32], hide: true
            }
            billboard: Muzzle { axis: [1.0f32,0.5f32,0.0f32] }
            light: Glow { flicker: .Some(Flicker { amount: 0.375f32, rate: 7.0f32, sway: 0.125f32 }) }
        })
    }
    if f.tick == 11u32 { f.set_billboard("shell", Muzzle { axis: [-0.25f32,1.0f32,0.5f32] }) }
    if f.tick == 21u32 {
        f.set_field("shell", "flight", Hold { hold: true })
        f.set_field("shell", "light", Glow { flicker: .None })
    }
    if f.tick == 41u32 { f.set_field("shell", "flight", Hold { hold: false }) }
    if f.tick == 51u32 { f.set_billboard("shell", std.json.Value.Null) }
    if f.tick == 55u32 { f.set_field("shell", "flight", std.json.Value.Null) }
    if f.tick == 67u32 {
        f.set_field("shell", "flight", Throw {
            velocity: [6.0f32,3.0f32,0.0f32], acceleration: [0.0f32,-9.8f32,0.0f32], seconds: 0.25f32, hide: true
        })
    }
    f.ui(s)
}
"""


def build(p):
    rev = p.call("session.attach")["revision"]
    scene = p.call("scene.patch", base=rev, requestKey="setup", ops=[
        dict(op="game.set", field="rules", value="game"),
        dict(op="game.set", field="play", value=dict(controls=dict(move=True), sdk=dict(version=1))),
        dict(op="terrain.configure", value=dict(form="flat", elevation=0, water="dry")),
        dict(op="create", id="shell", at=[0, 5, 0], components={
            "Driver": dict(),
            "Light": dict(color="#ff8c42", radius=5, lumens=900),
            "Visual": dict(kind="box", size=[.24, 2.4, .08], color="#ee7733"),
        }),
        dict(op="create", id="body", at=[10, 8, 0], components={
            "Driver": dict(),
            "Body": dict(kind="dynamic", terrain=False, shape=dict(type="box", halfExtents=[.5]*3)),
        }),
        dict(op="script.set", id="game", source=SCRIPT),
    ])
    return scene["revision"]


def start(p, revision, name):
    return p.call("run.start", revision=revision, seed=7, seat=0, requestKey=name)["run"]


def step(p, run, before, tick, key):
    return p.call("run.step", run=run, expectedTick=before, ticks=tick-before, requestKey=key)

TICKS = [1, 10, 11, 20, 21, 31, 40, 41, 50, 51, 54, 55, 66, 67, 73, 81, 82, 92]
ERRORS = ["billboard", "billboard", "flicker", "flicker", "either a curve", "needs seconds",
          "flight.seconds", "flight.at", "leaves the world", "unknown field", "dynamic Body"]


def close(a, b):
    return len(a) == len(b) and all(abs(i-j) < 0.00005 for i, j in zip(a, b))


def check_pose(actor, tick):
    # The first flight is cubic, with a twenty-tick hold and explicit cancellation.
    age = min(tick-1, 20) + max(0, min(54, tick)-41)
    u = age/120
    expected = [9*u*(1-u), 5, 12*u]
    if tick >= 67:
        elapsed = min(tick-67, 15)/60
        expected[0] += 6*elapsed
        expected[1] += 3*elapsed-4.9*elapsed**2
    assert close(actor["translation"], expected), (tick, actor["translation"], expected)
    assert abs(actor["seconds"] - tick/60) < .00001
    assert abs(sum(x*x for x in actor["rotation"])-1) < .00005
    if tick < 55:
        x, y, z, w = actor["rotation"]
        forward = [2*(x*z+y*w), 2*(y*z-x*w), 1-2*(x*x+y*y)]
        tangent = [9-18*u, 0, 12]
        assert close(forward, [v/sum(c*c for c in tangent)**.5 for v in tangent]), (tick, actor)
        yaw = .5*math.atan2(tangent[0], tangent[2])
        roll = age/60
        c, s = math.cos(yaw), math.sin(yaw)
        spin = [s*math.sin(roll), s*math.cos(roll), c*math.sin(roll), c*math.cos(roll)]
        assert close(actor["rotation"], spin), (tick, actor["rotation"], spin)
    if tick < 51:
        card = actor["billboard"]
        assert close(card["axis"], [1, .5, 0] if tick < 11 else [-.25, 1, .5])
        assert close([card[k] for k in ("anchor", "clearance", "sortCenter", "sortClearance")], [.2, .25, .5, 0])
    else:
        assert "billboard" not in actor
    light = actor["light"]
    if tick < 21:
        assert light["flicker"] == dict(amount=.375, rate=7, sway=.125), light
    else:
        assert "flicker" not in light
    assert actor["visible"] == (tick < 82)
    assert light["lumens"] == (900 if tick < 82 else 0)


def sample(p, run, before, tick, key):
    status = step(p, run, before, tick, key)
    assert status["tick"] == tick and not status.get("error"), status
    actor = p.call("play.actors", run=run, id="shell")["rows"][0]
    check_pose(actor, tick)
    info = p.call("play.inspect", run=run)
    assert info["state"]["ticks"] == tick and info["digest"] == status["digest"]
    return dict(tick=tick, actor=actor, state=info["state"], digest=info["digest"])


def verify(p, revision):
    run = start(p, revision, "launch")
    before, frames = 0, {}
    for tick in TICKS:
        frames[tick] = sample(p, run, before, tick, f"tick-{tick}")
        before = tick
    # The actor clock still advances through both a hold and a cancellation.
    def pose(t):
        return {key: value for key, value in frames[t]["actor"].items() if key != "seconds"}
    assert pose(21) == pose(31) == pose(40) == pose(41)
    assert pose(54) == pose(55) == pose(66)
    recording = p.call("run.recording", run=run)["recording"]
    assert not recording["inputs"] and recording["digest"] == frames[92]["digest"]
    # Seek into the hold and resume through a cancellation and a second flight.
    p.call("run.seek", run=run, expectedTick=before, tick=31, requestKey="replay")
    before = 31
    for tick in [40, 50, 55, 73, 92]:
        assert sample(p, run, before, tick, f"retry-{tick}") == frames[tick], tick
        before = tick
    faults = []
    for index, description in enumerate(ERRORS, 1):
        name = f"fault-{index}"
        run = start(p, revision, name)
        command = dict(id="fault", tick=1, input=dict(moveX=index/16))
        p.call("run.input", run=run, expectedTick=0, requestKey=f"queue-{name}", command=command)
        result = step(p, run, 0, 1, f"step-{name}")
        assert result["tick"] == 0 and result["failure"]["lastValidTick"] == 0, result
        assert description.lower() in result["error"].lower(), (index, result)
        faults.append(dict(command=command, description=description))
    print(f"Native flight, axial billboard and flicker matched at {len(frames)} ticks and {len(faults)} failures")
    app = p.export(revision)
    proof = p.temp / "commands.json"
    proof.write_text(json.dumps(dict(frames=list(frames.values()), faults=faults, recording=recording)))
    print(p.node("../e2e/timed-actors.mjs", app, proof))
    print(p.node("../e2e/timed-actor-pixels.mjs", app, proof))


if __name__ == "__main__":
    with fixture("timed-actors") as (p, _):
        verify(p, build(p))
