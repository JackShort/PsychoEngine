"""Move a continuous emitter across the listener in both preview workers' sound mixes."""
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
        if backend == "browser":
            # Only the browser's mix reports how its starts were scheduled.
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


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    with tempfile.TemporaryDirectory(prefix="film-audio-") as tmp:
        folder = Path(tmp)
        client = Client(parser.parse_args().engine.resolve(), folder / "state")
        client.env.pop("ENGINE_SOCKET", None)
        try:
            check(client, folder)
        finally:
            if client.session:
                client("session.close", requestKey="close")
