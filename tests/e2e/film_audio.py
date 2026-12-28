"""Move a continuous emitter across the listener in both preview workers' sound mixes, then a room
away from it, then put a wall in between. Capture a trip to another level and back in both, and
film a jump to a cell that no scene names. An ambient bed follows the tension of the game. Clips
have the samples of `audio.render`, also in a streamed world whose origin moves."""
from argparse import ArgumentParser
from pathlib import Path
import base64
import io
import math
import struct
import sys
import tempfile
import time
import wave

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root
from geometry_pool import read_png


SCRIPT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let t = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if t == 1i64 {
        return .Ok("{\"sounds\":[{\"cue\":\"motor\",\"instance\":\"craft\",\"at\":[-3,1,0],\"velocity\":[0,0,0]}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    if t == 8i64 {
        return .Ok("{\"sounds\":[{\"move\":\"craft\",\"at\":[3,1,0],\"velocity\":[1,0,0]}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    if t == 15i64 {
        return .Ok("{\"sounds\":[{\"stop\":\"craft\"}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    .Ok("{\"sounds\":[],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
}
"""


def replayed(client, run, ticks):
    """The samples that `audio.render` makes of a run."""
    file = client("audio.render", run=run, requestKey="mix")["artifact"]
    data = b"".join(base64.b64decode(client("artifact.read", id=file["id"], offset=at, bytes=196608)["data"])
                    for at in range(0, file["bytes"], 196608))
    with wave.open(io.BytesIO(data)) as track:
        return [v for (v,) in struct.iter_unpack("<h", track.readframes(ticks * 800))]


def same(backend, capture, mix):
    """But for its level a clip has the samples of `audio.render`, also while a voice or the listener moves."""
    with wave.open(capture["audioPath"]) as track:
        clip = [v for (v,) in struct.iter_unpack("<h", track.readframes(len(mix) // 2))]
    assert len(clip) == len(mix)
    level = sum(a * b for a, b in zip(clip, mix)) / sum(b * b for b in mix)
    apart = max(abs(a - level * b) for a, b in zip(clip, mix))
    print(backend, "against audio.render: level", round(level, 4), "at most", round(apart, 2), "apart")
    assert apart < 4, (backend, level, apart)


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
    mix = replayed(client, run, 20)
    for backend in "native", "browser":
        capture = client("render.capture", build=job["build"], recording=recording, camera="$game",
                         profile="compact", resolution=[160, 90], tick=0, warmup=0, frames=10,
                         fps=30, audio=True, backend=backend, requestKey="move-"+backend)
        same(backend, capture, mix)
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


ROOM = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    // The room stands around the listener, then 90 m away.
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    let hx = 90i64
    if tick < 50i64 {
        hx = 0i64
    }
    if tick == 2i64 || tick == 20i64 || tick == 62i64 {
        return .Ok("{\"actors\":{\"hut\":{\"translation\":[${hx},0,0]}},\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50},\"sounds\":[{\"cue\":\"clap\"}]}")
    }
    .Ok("{\"actors\":{\"hut\":{\"translation\":[${hx},0,0]}},\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
}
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


WALL = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    // The wall stands at z=-2. The first sound of each pair is behind it, the second as far away in the open.
    let ci = std.json.Cursor.new(input)
    let t = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if t == 10i64 {
        return .Ok("{\"sounds\":[{\"cue\":\"clap\",\"at\":[0,1,-4]}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    if t == 20i64 {
        return .Ok("{\"sounds\":[{\"cue\":\"clap\",\"at\":[0,1,6]}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    if t == 30i64 {
        return .Ok("{\"sounds\":[{\"cue\":\"hum\",\"instance\":\"h\",\"at\":[0,1,-4]}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    if t == 42i64 {
        return .Ok("{\"sounds\":[{\"move\":\"h\",\"at\":[0,1,6]}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    if t == 54i64 {
        return .Ok("{\"sounds\":[{\"stop\":\"h\"}],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
    }
    .Ok("{\"sounds\":[],\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
}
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


def tension(client, folder):
    """The crowd swells towards 2.6 times its level as in play, and back, in clips and in a film.
    A film from the middle starts at the level of its first tick."""
    beds = {}
    calm_script = r"""@deterministic
pub fn step(_state: str, _input: str) -> Result<str, str> {
    .Ok("{\"ui\":{\"tension\":0},\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
}
"""
    tense_script = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    let level = 0i64
    if tick >= 10i64 && tick < 40i64 {
        level = 1i64
    }
    .Ok("{\"ui\":{\"tension\":${level}},\"camera\":{\"eye\":[0,1,1],\"target\":[0,1,0],\"fov\":50}}")
}
"""
    for name, source in ("calm", calm_script), ("tense", tense_script):
        client.session = None
        client("project.create", path=str(folder / name), template="blank", requestKey="create-" + name)
        opened = client("session.open", project=str(folder / name), requestKey="open-" + name)
        client.session = opened["session"]
        play = dict(state={}, audio=dict(reverb=0, ambient=dict(preset="crowd", gain=.3)))
        ops = [dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=source)]
        revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey=name)["revision"]
        job = await_build(client, client("build.create", revision=revision, requestKey="build-" + name))
        assert job["state"] == "succeeded", job
        run = client("run.start", revision=revision, requestKey="start-" + name)["run"]
        client("run.step", run=run, expectedTick=0, ticks=70, requestKey="step-" + name)
        recording = client("run.recording", run=run)["recording"]
        tracks = {}
        for backend in "native", "browser":
            clip = client("render.capture", build=job["build"], recording=recording, camera="$game", profile="compact",
                          resolution=[160, 90], tick=0, warmup=0, frames=30, fps=30, audio=True, backend=backend,
                          requestKey=f"{name}-{backend}")
            tracks[backend] = clip["audioPath"]
        for part, start in ("film", 0), ("late film", 20):
            before = set((folder / name).rglob("mix.wav"))
            shot = dict(id="a", camera="game", range=[0, 30 - start // 2], startTick=start)
            sequence = dict(version=1, title=part, sensorMm=36, aspect=[16, 9], fps=[30, 1], shots=[shot])
            plan = client("film.plan", build=job["build"], recording=recording, sequence=sequence, width=160, height=90,
                          temporal=1, spatial=1, preset="review", warmup=1, outputs=["png", "wav"], passes=[],
                          requestKey=f"plan {name} {part}")
            film = client("film.render", plan=plan["id"], requestKey=f"film {name} {part}")
            while film["state"] in ("queued", "running"):
                film = client("job.wait", job=film["id"], timeoutMs=60000)
            assert film["state"] == "succeeded", film
            tracks[part], = set((folder / name).rglob("mix.wav")) - before
        for kind, path in tracks.items():
            start = 20 if kind == "late film" else 0
            with wave.open(str(path)) as track:
                def energy(tick):
                    track.setpos((tick - start) * 800)
                    return sum(x[0]**2 for x in struct.iter_unpack("<h", track.readframes(4 * 800)))
                beds[name, kind] = [energy(tick) for tick in (4, 12, 24, 36, 44, 54) if tick >= start]
        if name == "calm":
            client("session.close", requestKey="close-calm")
    # Halfway through each window of four ticks, with a time constant of 0.31 s.
    glide = lambda ticks: 1 - math.exp(-ticks / 60 / .31)
    top = 1.6 * glide(30)
    whole = [1, 1 + 1.6 * glide(4), 1 + 1.6 * glide(16), 1 + 1.6 * glide(28), 1 + top * (1 - glide(6)), 1 + top * (1 - glide(16))]
    late = [2.6, 2.6, 1 + 1.6 * (1 - glide(6)), 1 + 1.6 * (1 - glide(16))]
    for kind in "native", "browser", "film", "late film":
        rise = [(a / b)**.5 for a, b in zip(beds["tense", kind], beds["calm", kind])]
        print(kind, "crowd before, during and after the tension", rise)
        want = late if kind == "late film" else whole
        assert len(rise) == len(want) and all(abs(a - b) < .05 for a, b in zip(rise, want)), (kind, rise, want)


TRIP = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if tick == 4i64 || tick == 24i64 {
        return .Ok("{\"camera\":{\"eye\":[9,5,14],\"target\":[0,2,0],\"fov\":50},\"sounds\":[{\"cue\":\"clap\"}]}")
    }
    if tick == 10i64 {
        return .Ok("{\"camera\":{\"eye\":[9,5,14],\"target\":[0,2,0],\"fov\":50},\"level\":{\"to\":\"vault\"}}")
    }
    if tick == 30i64 {
        return .Ok("{\"camera\":{\"eye\":[9,5,14],\"target\":[0,2,0],\"fov\":50},\"level\":{\"to\":\"shore\"}}")
    }
    .Ok("{\"camera\":{\"eye\":[9,5,14],\"target\":[0,2,0],\"fov\":50}}")
}
"""


def trip(client, folder):
    client.session = None
    client("project.create", path=str(folder / "trip"), template="blank", requestKey="create-trip")
    opened = client("session.open", project=str(folder / "trip"), requestKey="open-trip")
    client.session = opened["session"]
    actor = lambda at, kind, color: dict(Transform=dict(translation=at), Visual=dict(kind=kind, size=[6, 5, 2], color=color))
    vault = dict(tags=["vault"], terrain=dict(form="flat", water="dry", turf="#315B6D"),
                 environment=dict(vegetation=0, fog=.12, sun=[.3, .8, -.5]))
    levels = dict(version=1, initial="shore", shared=["camera"], leadTicks=2, references=[], scenes=dict(shore={}, vault=vault))
    clap = dict(duration=.05, gain=.9, nodes=[dict(id="n", type="noise", seed=8)])
    play = dict(state={}, controls=dict(move=False, look=False), levels=levels, audio=dict(reverb=0, graphs=dict(clap=clap)))
    ops = [dict(op="create", id="key", components=actor([0, 2.5, -1], "box", "#E55525")),
           dict(op="create", id="gate", tags=["vault"], components=actor([0, 3, -1], "sphere", "#138AD0")),
           dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=TRIP)]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="trip")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build-trip"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start-trip")["run"]
    client("run.step", run=run, expectedTick=0, ticks=50, requestKey="step-trip")
    recording = client("run.recording", run=run)["recording"]
    seen, heard = {}, {}
    for backend in "native", "browser":
        shot = dict(build=job["build"], recording=recording, camera="$game", profile="compact", resolution=[320, 180], backend=backend)
        # Into the vault, on to the shore, and back in time.
        for turn, tick in enumerate((20, 45, 20, 5)):
            still = client("render.capture", tick=tick, requestKey=f"trip-{backend}-{turn}", **shot)
            _, _, depth, rows = read_png(Path(still["previews"][0]))
            seen[backend, turn] = [v for row in rows for i, v in enumerate(row) if i % depth < 3]
        clip = client("render.capture", tick=0, frames=25, fps=30, audio=True, requestKey="trip-" + backend, **shot)
        with wave.open(clip["audioPath"]) as track:
            def energy(tick):
                track.setpos(tick * 800)
                return sum(x[0]**2 for x in struct.iter_unpack("<h", track.readframes(4 * 800)))
            heard[backend] = [energy(tick) for tick in (4, 24)]
    apart = lambda a, b: sum(abs(x - y) for x, y in zip(seen[a], seen[b])) / len(seen[a])
    gaps = [apart(("native", turn), ("browser", turn)) for turn in range(4)]
    print("a trip to the vault and back: workers differ by", gaps, "and the levels by", apart(("browser", 0), ("browser", 1)), heard)
    assert max(gaps) < .5 and apart(("browser", 0), ("browser", 2)) < .5 and apart(("browser", 0), ("browser", 1)) > 5
    assert all(min(claps) > 1e6 for claps in heard.values()), heard


CROSSING = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if tick == 4i64 || tick == 34i64 {
        return .Ok("{\"camera\":{\"eye\":[0,2,6],\"target\":[0,1,0],\"fov\":50},\"sounds\":[{\"cue\":\"clap\"}]}")
    }
    if tick == 20i64 {
        return .Ok("{\"camera\":{\"eye\":[0,2,6],\"target\":[0,1,0],\"fov\":50},\"level\":{\"to\":\"c4_0_0\",\"carry\":{\"entities\":[\"hero\"]}}}")
    }
    .Ok("{\"camera\":{\"eye\":[0,2,6],\"target\":[0,1,0],\"fov\":50}}")
}
"""


def crossing(client, folder):
    client.session = None
    client("project.create", path=str(folder / "crossing"), template="blank", requestKey="create-crossing")
    opened = client("session.open", project=str(folder / "crossing"), requestKey="open-crossing")
    client.session = opened["session"]
    cells = dict(size=32, origins=dict(start=[0, 0, 0]), focus="hero", terrain=dict(segments=16, seed=9, relief=.2, ridges=2),
                 stream=dict(extent=dict(min=[-2, 0, -2], max=[6, 0, 2]), assign=True,
                             budget=dict(maxLive=25, loadsPerTick=4, maxEntities=4096, maxParked=32)))
    levels = dict(version=1, initial="start", shared=["camera", "hero"], leadTicks=2, references=["hero"],
                  scenes=dict(start={}), cells=cells)
    clap = dict(duration=.05, gain=.9, nodes=[dict(id="n", type="noise", seed=8)])
    play = dict(state={}, controls=dict(move=False, look=False), physics=dict(gravity=[0, 0, 0]), levels=levels,
                audio=dict(reverb=0, graphs=dict(clap=clap)))
    ops = [dict(op="create", id="hero", components=dict(Transform=dict(translation=[0, 2, 0]), Driver={})),
           dict(op="game.set", field="play", value=play),
           dict(op="game.set", field="terrain", value=dict(form="flat", water="dry")),
           dict(op="script.set", id="game", source=CROSSING)]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="crossing")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build-crossing"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start-crossing")["run"]
    client("run.step", run=run, expectedTick=0, ticks=48, requestKey="step-crossing")
    recording = client("run.recording", run=run)["recording"]
    for backend in "native", "browser":
        still = client("render.capture", build=job["build"], recording=recording, camera="$game", profile="compact",
                       resolution=[160, 90], tick=40, backend=backend, requestKey="crossing-" + backend)
        assert still["streamedCells"] == [dict(missing=0, settled=True)], (backend, still.get("streamedCells"))
    sequence = dict(version=1, title="Crossing", sensorMm=36, aspect=[16, 9], fps=[10, 1],
                    shots=[dict(id="walk", camera="game", range=[0, 8])])
    plan = client("film.plan", build=job["build"], recording=recording, sequence=sequence, width=160, height=90,
                  temporal=1, spatial=1, preset="review", warmup=1, outputs=["png", "wav"], passes=[], requestKey="plan")
    film = client("film.render", plan=plan["id"], requestKey="film")
    while film["state"] in ("queued", "running"):
        film = client("job.wait", job=film["id"], timeoutMs=60000)
    assert film["state"] == "succeeded", film.get("error")
    mix, = folder.joinpath("crossing").rglob("mix.wav")
    with wave.open(str(mix)) as track:
        size = 2 * track.getsampwidth()

        def loud(tick):
            track.setpos(tick * 800)
            data = track.readframes(3 * 800)
            return max(abs(int.from_bytes(data[i:i + size // 2], "little", signed=True)) for i in range(0, len(data), size)) \
                / 256 ** (size // 2) > .05
        heard = [loud(tick) for tick in (0, 4, 20, 34)]
    assert heard == [False, True, False, True], heard
    print("film crossed into c4_0_0 with both claps")


VOYAGE = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    // The origin of the frame follows the hero. The view cuts to the far side of the sound and back.
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    let actors_c = ci.field("actors") catch { _ => std.json.Cursor.new("{}") }
    let hero_c = actors_c.field("hero") catch { _ => std.json.Cursor.new("{}") }
    let tr_c = hero_c.field("translation") catch { _ => std.json.Cursor.new("[0,0,0]") }
    let x_c = tr_c.index(0u64) catch { _ => std.json.Cursor.new("0") }
    let hx = x_c.as_f64() catch { _ => 0.0f64 }
    let eye_x = hx
    if tick >= 30i64 && tick < 44i64 {
        eye_x = hx + 9.0f64
    }
    let tgt_x = hx + 3.0f64
    let ahead = hx + 4.5f64
    if tick == 2i64 {
        ahead = hx + 4.0f64
    }
    let is_cut = tick == 30i64 || tick == 44i64
    let rem = tick % 20i64
    if tick == 2i64 {
        return .Ok("{\"camera\":{\"eye\":[${eye_x},2,6],\"target\":[${tgt_x},1,0],\"fov\":50,\"cut\":${is_cut}},\"sounds\":[{\"cue\":\"motor\",\"instance\":\"craft\",\"at\":[${ahead},1,0],\"velocity\":[60,0,0]}]}")
    }
    if rem == 0i64 {
        return .Ok("{\"camera\":{\"eye\":[${eye_x},2,6],\"target\":[${tgt_x},1,0],\"fov\":50,\"cut\":${is_cut}},\"sounds\":[{\"move\":\"craft\",\"at\":[${ahead},1,0],\"velocity\":[60,0,0]}]}")
    }
    .Ok("{\"camera\":{\"eye\":[${eye_x},2,6],\"target\":[${tgt_x},1,0],\"fov\":50,\"cut\":${is_cut}}}")
}
"""


def voyage(client, folder):
    client.session = None
    client("project.create", path=str(folder / "voyage"), template="blank", requestKey="create-voyage")
    opened = client("session.open", project=str(folder / "voyage"), requestKey="open-voyage")
    client.session = opened["session"]
    cells = dict(size=32, origins=dict(start=[0, 0, 0]), focus="hero", terrain=dict(segments=16, seed=9, relief=.2, ridges=2),
                 stream=dict(extent=dict(min=[-2, 0, -2], max=[12, 0, 2]), recenter=1))
    levels = dict(version=1, initial="start", shared=["camera", "hero"], references=["hero"], scenes=dict(start={}), cells=cells)
    motor = dict(continuous=True, gain=.35, spatial=dict(distance=dict(model="inverse", min=3, max=100, rolloff=.05)),
                 nodes=[dict(type="oscillator", id="hum", hz=450)])
    play = dict(state={}, controls=dict(move=False, look=False), physics=dict(gravity=[0, 0, 0]), levels=levels,
                audio=dict(reverb=0, graphs=dict(motor=motor), graphMix=dict(spatial=dict(panning="pan"))))
    body = dict(velocity=[60, 0, 0], linearDamping=0, shape=dict(type="sphere", radius=.4))
    ops = [dict(op="create", id="hero", components=dict(Transform=dict(translation=[0, 4, 0]), Driver={}, Body=body)),
           dict(op="game.set", field="play", value=play),
           dict(op="game.set", field="terrain", value=dict(form="flat", water="dry")),
           dict(op="script.set", id="game", source=VOYAGE)]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="voyage")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build-voyage"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start-voyage")["run"]
    game = client("run.step", run=run, expectedTick=0, ticks=110, requestKey="step-voyage")
    assert game["tick"] == 110, game.get("error")
    recording = client("run.recording", run=run)["recording"]
    def sides(track):
        # How loud it is on either side in four ticks each, from the second sound of the voice on.
        return [math.sqrt(sum(v * v for v in track[at + side:at + 6400:2]) / 3200) for at in range(4 * 1600, 100 * 1600, 6400) for side in (0, 1)]
    want, heard = sides(replayed(client, run, 100)), {}
    for backend in "native", "browser":
        clip = client("render.capture", build=job["build"], recording=recording, camera="$game", profile="compact",
                      resolution=[160, 90], tick=0, warmup=0, frames=50, fps=30, audio=True, backend=backend,
                      requestKey="voyage-" + backend)
        with wave.open(clip["audioPath"]) as track:
            got = sides([v for (v,) in struct.iter_unpack("<h", track.readframes(100 * 800))])
        print(backend, "sides of a voyage", [round(v) for v in got], "in audio.render", [round(v * .82) for v in want])
        heard[backend] = got
        # A listener of a clip glides to where the camera of a tick was, and so follows a metre behind.
        assert all(abs(a / (.82 * b) - 1) < .15 for a, b in zip(got, want)), (backend, got, want)
    assert all(abs(a / b - 1) < .001 for a, b in zip(*heard.values())), heard


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parts = {part.__name__: part for part in (check, voyage, room, wall, tension, trip, crossing)}
    parser.add_argument("parts", nargs="*", metavar="part", help=", ".join(parts))
    options = parser.parse_args()
    if unknown := set(options.parts) - set(parts):
        parser.error(f"no part {', '.join(sorted(unknown))}, there are {', '.join(parts)}")
    with tempfile.TemporaryDirectory(prefix="film-audio-") as tmp:
        folder = Path(tmp)
        client = Client(options.engine.resolve(), folder / "state")
        client.env.pop("ENGINE_SOCKET", None)
        try:
            for name in options.parts or parts:
                began = time.monotonic()
                try:
                    parts[name](client, folder)
                    print(name, "passed in", round(time.monotonic() - began), "s", flush=True)
                finally:
                    if client.session:
                        client("session.close", requestKey="close-"+name)
        finally:
            client.session = None
