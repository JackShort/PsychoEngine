"""Deliver a film with sound as MP4 and WebM through FFmpeg, from a folder with an awkward name.

Needs FFmpeg and ffprobe, on PATH or in ENGINE_FFMPEG and ENGINE_FFPROBE. It also checks what the
engine says without them.
"""
from argparse import ArgumentParser
from pathlib import Path
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root

FPS, SECONDS = 24, 5
# Clicks at uneven times, so that the engine can measure a delay of the encoded sound.
SCRIPT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if tick == 7i64 || tick == 31i64 || tick == 64i64 || tick == 120i64 || tick == 150i64 || tick == 221i64 || tick == 262i64 {
        return .Ok("{\"sounds\":[{\"cue\":\"click\"}]}")
    }
    .Ok("{\"sounds\":[]}")
}
"""


def author(client, project):
    client("project.create", path=str(project), template="blank", requestKey="create")
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    click = dict(duration=.12, nodes=[dict(type="oscillator", id="tone", hz=620)])
    play = dict(state={}, sdk=dict(version=1), controls=dict(move=False, look=False), audio=dict(graphs=dict(click=click)))
    box = {"Transform": {"translation": [0, 1, 0]}, "Visual": {"kind": "box", "size": [1, 2, 1], "color": "#C05030"}}
    revision = client("scene.patch", base=opened["revision"], requestKey="scene", ops=[
        dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=SCRIPT),
        dict(op="create", id="post", at=[0, 1, 0], components=box)])["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start")["run"]
    assert client("run.step", run=run, expectedTick=0, ticks=60*SECONDS, requestKey="step")["tick"] == 60*SECONDS
    return job["build"], client("run.recording", run=run)["recording"]


def render(client, build, recording):
    shot = dict(id="turn", range=[0, FPS*SECONDS], tracks=dict(eye=[2, 2, 4], target=[0, 1, 0], focalMm=30))
    plan = client("film.plan", build=build, recording=recording, requestKey="plan", width=640, height=360, preset="review",
                  temporal=1, spatial=1, warmup=2, outputs=["png", "wav"], passes=[],
                  sequence=dict(version=1, title="Turn", sensorMm=36, aspect=[16, 9], fps=[FPS, 1], shots=[shot]))["id"]
    job = await_build(client, client("film.render", plan=plan, requestKey="render"), 900)
    assert job["state"] == "succeeded", str(job)[:1300]
    assert client("film.verify", plan=plan)["valid"]
    return plan


def deliver(client, project, plan, suffix="", **options):
    form = options["format"]
    movie = client("film.encode", plan=plan, requestKey=f"{form}{suffix}", adapter="ffmpeg", **options)
    file = (project/movie["path"]).resolve()
    assert file.is_file() and file.name == f"delivery{suffix}.{form}", file
    assert hashlib.sha256(file.read_bytes()).hexdigest() == movie["media"]["sha256"]
    assert movie["verified"] and movie["adapter"] == "ffmpeg" and movie["decoded"] == FPS*SECONDS, movie
    assert abs(movie["samples"]-48000*SECONDS) <= 48000/FPS, movie["samples"]
    wave = movie["waveform"]
    assert wave["status"] == "compared" and abs(wave["peakOffsetSamples"]) <= wave["toleranceSamples"], wave
    print(form, suffix, movie["video"], movie["audio"], [movie["width"], movie["height"]], file.stat().st_size, "bytes, sound off by",
          wave["peakOffsetSamples"], "samples", flush=True)


def refused(client, plan, *parts):
    try:
        client("film.encode", plan=plan, format="mp4", adapter="ffmpeg", requestKey="refused")
    except RuntimeError as e:
        assert all(part in str(e) for part in parts), e
        return str(e).splitlines()[1]
    raise AssertionError("a movie was made without FFmpeg")


def middle(picture):
    """How red and how blue the middle of a picture is."""
    raw = subprocess.run([os.environ.get("ENGINE_FFMPEG", "ffmpeg"), "-v", "error", "-i", str(picture), "-vf",
                          "crop=20:20,format=rgb24", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
    return sum(raw[0::3]), sum(raw[2::3])


def check(client, folder):
    # A percent sign starts a frame number in FFmpeg's own patterns.
    project = folder/"Film für 灯 & Co, 100%03d"/"it's a game"
    project.parent.mkdir()
    made = author(client, project)
    # The box turns blue after the build. A film of the build still has the red one.
    newest = client("session.attach")["revision"]
    client("scene.patch", base=newest, requestKey="blue", ops=[
        dict(op="set", entity="post", component="Visual", field="color", value="#2040E0")])
    plan = render(client, *made)
    red, blue = middle(next(iter(sorted(project.rglob(f"{plan}/**/*.png")))))
    assert red > 1.5*blue, f"the film shows the newest box instead of the one of its build: red {red}, blue {blue}"
    found = {k: client.env.get(k) for k in ("ENGINE_FFMPEG", "ENGINE_FFPROBE")}
    client.env |= dict(ENGINE_FFMPEG=str(folder/"no-ffmpeg"), ENGINE_FFPROBE=str(folder/"no-ffprobe"))
    print(refused(client, plan, "ENGINE_FFPROBE", "no-ffprobe", "Master files are intact"))
    for name, value in found.items():
        client.env.pop(name)
        if value:
            client.env[name] = value
    deliver(client, project, plan, format="mp4")
    deliver(client, project, plan, format="webm")
    deliver(client, project, plan, "-320x180", format="mp4", width=320, height=180)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    args = parser.parse_args()
    for name in ("ffmpeg", "ffprobe"):
        assert os.environ.get("ENGINE_"+name.upper()) or shutil.which(name), f"{name} is not installed"
    with tempfile.TemporaryDirectory(prefix="film-delivery-") as tmp:
        folder = Path(tmp).resolve()
        client = Client(args.engine.resolve(), folder/"state")
        client.env.pop("ENGINE_SOCKET", None)
        try:
            check(client, folder)
        finally:
            if client.session:
                client("session.close", requestKey="close")
