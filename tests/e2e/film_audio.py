"""Move a continuous emitter across the listener in both preview workers' sound mixes, then a room
away from it, then put a wall in between."""
from argparse import ArgumentParser
from pathlib import Path
import struct
import sys
import tempfile
import wave

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root


SCRIPT = """
function step(f){
  const t=f.tick
  const sounds=t===1?[{cue:'motor',instance:'craft',at:[-3,1,0],velocity:[0,0,0]}]:
    t===8?[{move:'craft',at:[3,1,0],velocity:[1,0,0]}]:
    t===15?[{stop:'craft'}]:[]
  return {sounds,camera:{eye:[0,1,1],target:[0,1,0],fov:50}}
}
return {step}
"""


def check(client, folder):
    client("project.create", path=str(folder / "project"), template="blank", requestKey="create")
    opened = client("session.open", project=str(folder / "project"), requestKey="open")
    client.session = opened["session"]
    motor = dict(continuous=True, bus="effects", gain=.35,
                 spatial=dict(distance=dict(model="inverse", min=3, max=100, rolloff=.05)),
                 nodes=[dict(type="oscillator", id="hum", hz=450)])
    play = dict(state={}, sdk=dict(version=1), controls=dict(move=False, look=False),
                audio=dict(graphs=dict(motor=motor), graphMix=dict(spatial=dict(panning="pan"))))
    ops = [dict(op="game.set", field="play", value=play),
           dict(op="script.set", id="game", source=SCRIPT)]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start")["run"]
    game = client("run.step", run=run, expectedTick=0, ticks=20, requestKey="step")
    assert game["tick"] == 20, game.get("error")
    recording = client("run.recording", run=run)["recording"]
    for backend in "native", "browser":
        capture = client("render.capture", build=job["build"], recording=recording, camera="$game",
                         profile="compact", resolution=[160, 90], tick=0, warmup=0, frames=10,
                         fps=30, audio=True, backend=backend, requestKey="move-"+backend)
        report = capture["audioReport"]
        assert report["maxDriftSamples"] <= 1 and not report["continuous"]["state"]["dropped"]
        with wave.open(capture["audioPath"]) as track:
            assert (track.getnchannels(), track.getsampwidth(), track.getframerate()) == (2, 2, 48000)

            def energy(tick):
                track.setpos(tick * 800)
                left, right = zip(*struct.iter_unpack("<hh", track.readframes(1600)))
                return sum(x*x for x in left), sum(x*x for x in right)

            # Moving one voice must change its pan even if the move itself has no cue.
            before, after, stopped = energy(4), energy(11), energy(18)
            assert before[0] > before[1] and after[1] > after[0], (before, after)
            assert max(stopped) * 100 < min(before[0], after[1]), stopped
        print(backend, "source crossed the listener and stopped", before, after, stopped)


ROOM = """
return {step(f){
  // The room stands around the listener, then 90 m away.
  const out={actors:{hut:{translation:[f.tick<50?0:90,0,0]}},camera:{eye:[0,1,1],target:[0,1,0],fov:50}}
  if([2,20,62].includes(f.tick))out.sounds=[{cue:'clap'}]
  return out
}}
"""


def room(client, folder):
    client.session = None
    client("project.create", path=str(folder / "room"), template="blank", requestKey="create-room")
    opened = client("session.open", project=str(folder / "room"), requestKey="open-room")
    client.session = opened["session"]
    clap = dict(duration=.05, gain=.9, nodes=[dict(id="n", type="noise", seed=8)])
    zone = dict(id="hut", entity="hut", center=[0, 1, 0], halfExtents=[3, 2, 3], send=1, room=.8)
    play = dict(state={}, controls=dict(move=False, look=False),
                audio=dict(reverb=0, graphs=dict(clap=clap), graphMix=dict(zones=[zone])))
    ops = [dict(op="create", id="hut", components=dict(Transform=dict(translation=[0, 0, 0]), Driver={})),
           dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=ROOM)]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="room")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build-room"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start-room")["run"]
    client("run.step", run=run, expectedTick=0, ticks=110, requestKey="step-room")
    recording = client("run.recording", run=run)["recording"]
    tails = {}
    for backend in "native", "browser":
        capture = client("render.capture", build=job["build"], recording=recording, camera="$game",
                         profile="compact", resolution=[160, 90], tick=0, warmup=0, frames=50,
                         fps=30, audio=True, backend=backend, requestKey="room-"+backend)
        with wave.open(capture["audioPath"]) as track:
            def energy(tick):
                track.setpos(tick * 800)
                return sum(x[0]**2 for x in struct.iter_unpack("<h", track.readframes(12 * 800)))
            tails[backend] = first, inside, away = energy(6), energy(28), energy(70)
        assert inside > 1e6 and away * 1000 < inside, (backend, inside, away)
        print(backend, "tail of the first clap, inside the room and after it moved", first, inside, away)
    # The game's camera takes over from the scene's at tick 1, and the room is heard from there on.
    assert all(abs(n / b - 1) < .01 for n, b in list(zip(*tails.values()))[:2]), tails


WALL = """
return {step(f){
  // The wall stands at z=-2. The first sound of each pair is behind it, the second as far away in the open.
  const t=f.tick,far=[0,1,-4],open=[0,1,6]
  const sounds=t===10?[{cue:'clap',at:far}]:t===20?[{cue:'clap',at:open}]:
    t===30?[{cue:'hum',instance:'h',at:far}]:t===42?[{move:'h',at:open}]:t===54?[{stop:'h'}]:[]
  return {sounds,camera:{eye:[0,1,1],target:[0,1,0],fov:50}}
}}
"""


def wall(client, folder):
    client.session = None
    client("project.create", path=str(folder / "wall"), template="blank", requestKey="create-wall")
    opened = client("session.open", project=str(folder / "wall"), requestKey="open-wall")
    client.session = opened["session"]
    noise = [dict(id="n", type="noise", seed=8)]
    spatial = dict(distance=dict(model="linear", min=20, max=100, rolloff=1),
                   occlusion=dict(default=dict(transmission=.1, lowpass=800)))
    play = dict(state={}, controls=dict(move=False, look=False), physics=dict(gravity=[0, 0, 0]),
                audio=dict(reverb=0, graphMix=dict(spatial=spatial), graphs=dict(
                    clap=dict(duration=.05, gain=.5, nodes=noise), hum=dict(continuous=True, gain=.3, fade=.01, nodes=noise))))
    body = dict(kind="static", shape=dict(type="box", halfExtents=[4, 4, .1]))
    ops = [dict(op="create", id="wall", components=dict(Transform=dict(translation=[0, 1, -2]), Body=body)),
           dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=WALL)]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="wall")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build-wall"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start-wall")["run"]
    client("run.step", run=run, expectedTick=0, ticks=60, requestKey="step-wall")
    recording = client("run.recording", run=run)["recording"]
    heard = {}
    for backend in "native", "browser":
        capture = client("render.capture", build=job["build"], recording=recording, camera="$game",
                         profile="compact", resolution=[160, 90], tick=0, warmup=0, frames=28,
                         fps=30, audio=True, backend=backend, requestKey="wall-"+backend)
        with wave.open(capture["audioPath"]) as track:
            def energy(tick, ticks):
                track.setpos(tick * 800)
                return sum(l*l + r*r for l, r in struct.iter_unpack("<hh", track.readframes(ticks * 800)))
            heard[backend] = clap, clear, hum, moved = energy(10, 5), energy(20, 5), energy(33, 8), energy(45, 8)
        print(backend, "claps and hum behind the wall and in the open", heard[backend])
        assert clear > 10 * clap > 0 and moved > 10 * hum > 0, (backend, heard[backend])
    assert all(abs(n / b - 1) < .01 for n, b in zip(*heard.values())), heard


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    with tempfile.TemporaryDirectory(prefix="film-audio-") as tmp:
        folder = Path(tmp)
        client = Client(parser.parse_args().engine.resolve(), folder / "state")
        client.env.pop("ENGINE_SOCKET", None)
        try:
            for test in check, room, wall:
                try:
                    test(client, folder)
                finally:
                    if client.session:
                        client("session.close", requestKey="close-"+test.__name__)
        finally:
            client.session = None
