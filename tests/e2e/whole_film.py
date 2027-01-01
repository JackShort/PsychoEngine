"""Make whole films of a small game and look at what came out: the interface in stills, clips and films, a
flash and a click that belong together, colors, seams, and what happens when a film can't be finished.

The game flashes a white wall and clicks in the same tick, once a second. A film of it says how far picture and
sound are apart, at its start and at its end. Whether it looks right is for a person to say, so --out keeps
everything, with the frames that the checks looked at in `look`.

Needs the engine, the web player, a WebGPU browser, FFmpeg and, for stills of the native renderer, the desktop
player. It draws on the graphics card. WHOLE_FILM_ONLY names the parts to run, such as
vulkan,browser,interface, and a part that ran before in the same --out makes its films again.
"""
import argparse
from array import array
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root, workplace

FPS, SIZE, SECONDS, TICK = 24, (640, 360), 12, 72
FFMPEG, FFPROBE = os.environ.get("ENGINE_FFMPEG", "ffmpeg"), os.environ.get("ENGINE_FFPROBE", "ffprobe")
# A flash lasts five ticks, so two pictures of 24 a second.
SCRIPT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    let rem = tick % 60i64
    let flash_y = -40.0f64
    if tick >= 60i64 && rem < 5i64 {
        flash_y = 2.2f64
    }
    let ang = tick.to_f64() / 60.0f64
    let ry = std.f64.sin(ang)
    let rw = std.f64.cos(ang)
    if tick >= 60i64 && rem == 0i64 {
        return .Ok("{\"state\":{\"n\":${tick}},\"actors\":{\"flash\":{\"translation\":[0,${flash_y},-3]},\"turn\":{\"rotation\":[0,${ry},0,${rw}]}},\"sounds\":[{\"cue\":\"click\"}]}")
    }
    .Ok("{\"state\":{\"n\":${tick}},\"actors\":{\"flash\":{\"translation\":[0,${flash_y},-3]},\"turn\":{\"rotation\":[0,${ry},0,${rw}]}},\"sounds\":[]}")
}
"""
INTERFACE = dict(
    jsx="""function handle(){}
function view(u){
  const n=u.game.state.n
  return <screen><panel id="box"><text id="tick">{"Zeit "+n+" für Käthe"}</text></panel>
    <panel id="red"/><panel id="green"/><panel id="blue"/><panel id="bar" class={n>0?"on":"off"}/></screen>
}""",
    css="""text{color:#ffffff;font-size:22px}
#box{position:absolute;left:16px;top:16px;padding:10px;background:#102040c0;border-radius:12px}
#red{position:absolute;right:16px;top:16px;width:60px;height:40px;background:#ff2010}
#green{position:absolute;right:84px;top:16px;width:60px;height:40px;background:#20c040}
#blue{position:absolute;right:152px;top:16px;width:60px;height:40px;background:#2040ff80}
#bar{position:absolute;left:0;bottom:0;width:100%;height:24px;background:#ff8000;opacity:0;transition:opacity 400ms linear}
#bar.on{opacity:1}""")
COLORS = ["#c8342c", "#e8a030", "#e8e4d0", "#58a838", "#30a0b8", "#3858c8", "#8848c0", "#808080"]


def author(client, project, seconds):
    client("project.create", path=str(project), template="blank", requestKey="create")
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    click = dict(duration=.05, gain=.8, nodes=[dict(id="n", type="noise", seed=8)])
    solid = lambda size, color, **more: {"Visual": dict(kind="box", size=size, color=color, roughness=.8, **more)}
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#48556a")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0), sdk=dict(version=1), controls=dict(move=False, look=False),
                                                     audio=dict(reverb=0, graphs=dict(click=click)))),
        dict(op="script.set", id="game", source=SCRIPT),
        dict(op="ui.set", source=INTERFACE),
        dict(op="route.set", id="empty", route=dict(ticks=60 * seconds, commands=[])),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 7])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 1.4, 0], fov=45)),
        dict(op="create", id="flash", at=[0, -40, -3], components={**solid([7, 4, .1], "#ffffff", emission=6), "Driver": {}}),
        dict(op="create", id="turn", at=[0, .6, 1], components={**solid([.9, .9, .9], "#d0b060"), "Driver": {}}),
        *(dict(op="create", id=f"swatch{i}", at=[(i - 3.5) * .62, 1.9, 0], components=solid([.55, .8, .1], color))
          for i, color in enumerate(COLORS)),
    ]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    run = client("run.start", revision=revision, requestKey="start")["run"]
    assert client("run.step", run=run, expectedTick=0, ticks=60 * seconds, requestKey="step")["tick"] == 60 * seconds
    return dict(session=client.session, revision=revision, build=job["result"]["build"],
                recording=client("run.recording", run=run)["recording"])


class Studio:
    """The game, and the requests that make films of it. Every request is made anew."""

    def __init__(self, client, out, game, project):
        self.client, self.out, self.game, self.project, self.keys = client, out, game, project, 0
        # Python opens no longer path than 259 characters on Windows without the mark.
        self.files = Path("\\\\?\\" + str(project.resolve())) if os.name == "nt" else project
        # Another seed is another film, so none of it is there from an earlier run.
        self.seed = int(time.time()) % 1_000_000_000
        # The folder of a worker that was killed stays for a day.
        self.before = set(scratch(self))
        self.look = out / "look"
        self.look.mkdir(exist_ok=True)

    def __call__(self, operation, **arguments):
        self.keys += 1
        return self.client(operation, requestKey=f"{operation}-{time.time_ns()}-{self.keys}", **arguments)

    def capture(self, **arguments):
        return self("render.capture", build=self.game["build"], recording=self.game["recording"], camera="camera", jitter=False, **arguments)

    def plan(self, frames, size=SIZE, outputs=("png", "wav"), shot=None, source=None, **more):
        """A camera that glides past, so that a jump would show."""
        path = lambda a, b: dict(interpolation="linear", keys=[dict(frame=0, value=a), dict(frame=FPS * SECONDS, value=b)])
        shot = shot or dict(tracks=dict(eye=path([-1.5, 2, 7], [1.5, 2, 7]), target=[0, 1.4, 0], focalMm=30))
        sequence = dict(version=1, title="Whole film", sensorMm=36, aspect=list(size), fps=[FPS, 1],
                        shots=[dict(id="one", range=[0, FPS * SECONDS], **shot)])
        settings = dict(dict(preset="review", temporal=1, spatial=1, warmup=2, passes=[], samplingSeed=self.seed), **more)
        if source is None:
            source = dict(recording=self.game["recording"])
        return self("film.plan", build=self.game["build"], **source, sequence=sequence, range=list(frames),
                    width=size[0], height=size[1], outputs=list(outputs), **settings)["id"]

    def render(self, plan, operation="film.render", **more):
        job = await_build(self.client, self(operation, plan=plan, **more), 900)
        assert job["state"] == "succeeded", str(job)[:2000]
        return job["result"]

    def folder(self, plan):
        return self.files / ".engine/films" / plan

    def png(self, plan, frame):
        return self.folder(plan) / f"png/{frame:06}.png"


def tool(*command, **more):
    done = subprocess.run(list(map(str, command)), capture_output=True, **more)
    assert not done.returncode, done.stderr.decode(errors="replace")[-1500:]
    return done.stdout


def pixels(file, size, *before, select=()):
    """The pictures of a file as FFmpeg shows them, as bytes of RGB."""
    # Without these flags its quick way back from YUV makes everything one step darker.
    exact = ["-sws_flags", "accurate_rnd+full_chroma_int+full_chroma_inp+bicubic"]
    raw = tool(FFMPEG, "-v", "error", *before, "-i", file, *select, *exact, "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "-")
    n = size[0] * size[1] * 3
    assert raw and len(raw) % n == 0, (len(raw), n)
    return [raw[i:i + n] for i in range(0, len(raw), n)]


def spot(picture, size, x, y, reach=3):
    """The mean color around a place."""
    all_ = [picture[((y + j) * size[0] + x + i) * 3:][:3] for j in range(-reach, reach + 1) for i in range(-reach, reach + 1)]
    return [round(sum(p[c] for p in all_) / len(all_), 1) for c in range(3)]


def apart(a, b):
    """How far two pictures are apart: the mean and the largest step, and the share of values more than 8 apart."""
    assert len(a) == len(b), (len(a), len(b))
    gaps = [abs(x - y) for x, y in zip(a, b)]
    return dict(mean=round(sum(gaps) / len(gaps), 3), most=max(gaps), far=round(sum(g > 8 for g in gaps) / len(gaps), 5))


def stills(name, backend):
    """A still with the interface, the interface alone, and a clip that ends at the same tick, all by one renderer."""
    def part(s):
        if name == "dx12" and os.name != "nt":
            return
        if backend == "native" and os.name == "nt":
            s.client.env["WGPU_BACKEND"] = name
        for mode in "composite", "layer":
            got = s.capture(tick=TICK, resolution=list(SIZE), interface=mode, backend=backend)
            assert got["backend"] == backend and "backendFallback" not in got, got
            if mode == "layer":
                shutil.copyfile(got["interfaceLayers"][0]["path"], s.look / f"layer-{name}.png")
            else:
                shutil.copyfile(got["previews"][0], s.look / f"still-{name}.png")
        clip = s.capture(tick=TICK - 24, frames=13, fps=30, resolution=list(SIZE), interface="composite", backend=backend, format="mp4")
        shutil.copyfile(clip["videoPath"], s.look / f"clip-{name}.mp4")
        s.client("render.close")
        s.client.env.pop("WGPU_BACKEND", None)
        last, still = pixels(clip["videoPath"], SIZE), pixels(s.look / f"still-{name}.png", SIZE)[0]
        assert len(last) == 13, len(last)
        print(name, "last frame of the clip against the still", apart(last[-1], still), flush=True)
        # Drawn after color and grain, so opaque colors arrive as they were written.
        red, green = spot(still, SIZE, 594, 36), spot(still, SIZE, 526, 36)
        print(name, "red", red, "green", green, "bar", spot(still, SIZE, 320, 350), flush=True)
        assert max(abs(a - b) for a, b in zip(red + green, [255, 32, 16, 32, 192, 64])) <= 1, (name, red, green)
    return part


def interface(s):
    """The interface in a film, and what the renderers made in the parts before, side by side."""
    if not (s.look / "still-browser.png").is_file():
        PARTS["browser"](s)
    show = lambda name: pixels(s.look / f"{name}.png", SIZE)[0]
    for name in "vulkan", "dx12":
        if (s.look / f"still-{name}.png").is_file():
            still, layer = apart(show(f"still-{name}"), show("still-browser")), apart(show(f"layer-{name}"), show("layer-browser"))
            print(name, "still against the browser", still, "layer", layer, flush=True)
            assert still["mean"] < 3 and layer["mean"] < 1, (name, still, layer)
    # Frame 28 of 24 a second is centered on tick 71.25, frame 29 on 73.75.
    plan = s.plan([24, 48], outputs=["png"], interface="composite", shot=dict(camera="camera"))
    s.render(plan)
    movie = s("film.encode", plan=plan, format="mp4", adapter="ffmpeg")
    shown = pixels(s.files / movie["path"], SIZE)
    assert len(shown) == 24, len(shown)
    for frame in 24, 28, 47:
        shutil.copyfile(s.png(plan, frame), s.look / f"film-interface-{frame}.png")
        gap = apart(shown[frame - 24], pixels(s.png(plan, frame), SIZE)[0])
        print("film frame", frame, "movie against the picture", gap, flush=True)
        assert gap["mean"] < 2.5, (frame, gap)
    frame = pixels(s.png(plan, 28), SIZE)[0]
    print("film frame 28 against the still", apart(frame, show("still-browser")), flush=True)
    assert max(abs(a - b) for a, b in zip(spot(frame, SIZE, 594, 36), [255, 32, 16])) <= 1


def flashes(file):
    """When the wall begins to flash, in seconds as a player shows the pictures."""
    probed = json.loads(tool(FFPROBE, "-v", "error", "-select_streams", "v", "-show_entries", "frame=pts_time", "-of", "json", file))
    times = [float(f["pts_time"]) for f in probed["frames"]]
    small = tool(FFMPEG, "-v", "error", "-i", file, "-fps_mode", "passthrough", "-vf", "crop=iw/2:ih/4:iw/4:ih/8,scale=1:1:flags=area", "-f", "rawvideo", "-pix_fmt", "gray", "-")
    assert len(small) == len(times), (len(small), len(times))
    level = (min(small) + max(small)) / 2
    return [t for t, a, b in zip(times[1:], small, small[1:]) if a < level <= b], len(times), times


def clicks(file):
    """When a click begins, in seconds on the same clock. FFmpeg fills the time before the first sample."""
    data = array("h")
    data.frombytes(tool(FFMPEG, "-v", "error", "-i", file, "-map", "0:a:0", "-af", "aresample=48000:async=1:first_pts=0", "-ac", "1", "-f", "s16le", "-"))
    loud, out, quiet = max(map(abs, data)) / 8, [], 48000
    for i, v in enumerate(data):
        if abs(v) < loud:
            quiet += 1
        else:
            if quiet > 12000:
                out.append(i / 48000)
            quiet = 0
    return out, len(data) / 48000


def together(name, file, seconds):
    seen, count, times = flashes(file)
    heard, length = clicks(file)
    gaps = [round((b - a) * 1000, 2) for a, b in zip(seen, heard)]
    print(name, count, "frames, the last at", round(times[-1], 4), "s, sound", round(length, 4), "s, clicks after flashes in ms", gaps, flush=True)
    assert count == FPS * seconds and len(seen) == len(heard) == seconds - 1, (name, count, seen, heard)
    # A picture shows the middle of its time. A flash in its first half shows in the same picture.
    assert max(map(abs, gaps)) <= 1000 / FPS / 2 and max(gaps) - min(gaps) < 2, (name, gaps)
    assert abs(length - seconds) <= .03 and times[0] == 0 and abs(times[-1] - (count - 1) / FPS) < .002, (name, length, times[0], times[-1])


def sound(s):
    """Movies of the whole take: length, frames, sound and picture together, colors as in the pictures."""
    plan = s.plan([0, FPS * SECONDS])
    done = s.render(plan)
    print("film", done["renderedFrames"], "frames in", round(done["seconds"], 1), "s", flush=True)
    for form in "mp4", "webm":
        movie = s("film.encode", plan=plan, format=form, adapter="ffmpeg")
        file = s.files / movie["path"]
        together("ffmpeg " + form, file, SECONDS)
        shown = pixels(file, SIZE)
        for frame in 0, 100, FPS * 6, FPS * SECONDS - 1:
            still = pixels(s.png(plan, frame), SIZE)[0]
            gap = apart(shown[frame], still)
            swatches = [[round(a - b, 1) for a, b in zip(spot(shown[frame], SIZE, x, y), spot(still, SIZE, x, y))] for x, y in ((320, 60), (320, 320), (60, 200))]
            print(form, "frame", frame, "against its picture", gap, "shift of three places", swatches, flush=True)
            bias = [round(sum(a - b for a, b in zip(shown[frame][c::3], still[c::3])) / len(still) * 3, 2) for c in range(3)]
            print("mean shift of red, green and blue", bias, flush=True)
            assert gap["mean"] < 2.5 and max(map(abs, bias)) < .5, (form, frame, gap, bias)
        shutil.copyfile(file, s.look / f"sound.{form}")
    movie = s("film.encode", plan=plan, format="webm")
    together("the browser's webm", s.files / movie["path"], SECONDS)
    for frame in 0, FPS, FPS * 6 + 1, FPS * SECONDS - 1:
        shutil.copyfile(s.png(plan, frame), s.look / f"sound-{frame}.png")
    for form in "mp4", "webm":
        clip = s.capture(tick=0, frames=30 * 5, fps=30, resolution=list(SIZE), audio=True, format=form)
        seen, count, times = flashes(clip["videoPath"])
        heard, length = clicks(clip["videoPath"])
        gaps = [round((b - a) * 1000, 2) for a, b in zip(seen, heard)]
        print("clip", form, count, "frames, sound", round(length, 4), "s, clicks after flashes in ms", gaps, flush=True)
        assert count == 150 and len(gaps) == 4 and max(map(abs, gaps)) <= 1000 / 30, (count, seen, heard)
    s.client("render.close")


def sums(folder, frames):
    return [hashlib.sha256((folder / f"png/{f:06}.png").read_bytes()).hexdigest() for f in frames]


def recordings(s):
    """An older take needs a successful replay, and the same final state or observation."""
    current = s.game["recording"]
    previous = dict(current, simulation="1" * 64, integrity="2" * 64)

    def replay(**source):
        return s.plan([0, 2], outputs=["png"], source=source)

    expected = replay(recording=current)
    assert replay(recordingText=json.dumps(current)) == expected
    assert replay(recording=previous) == expected
    assert replay(recording=dict(previous, digest="3" * 64)) == expected
    assert replay(recording=dict(previous, seen="")) == expected
    # The unpinned routes stop at the sequence end, even when the route is longer.
    assert replay(take="empty") == replay()
    for source, parts in (
        (dict(recording=dict(previous, digest="3" * 64, seen="")), ("another version of the engine", "Record it again")),
        (dict(recording=dict(current, integrity="4" * 64)), ("recording integrity or state mismatch",)),
        (dict(recording=dict(previous, version=current["version"] + 1)), ("incompatible take and build",)),
        (dict(recording=dict(previous, inputs="oops")), ("invalid recording",)),
        (dict(recording=dict(previous, inputs=[dict(action="input", id="!", tick=1, seat=0, input={})])), ("invalid_input_id",)),
        (dict(recording=dict(current, rows=[])), ("invalid recording", "rows")),
        (dict(recordingText=json.dumps(dict(previous, events=[]))), ("invalid recordingText", "events")),
        (dict(recordingText="{"), ("invalid recordingText",)),
        (dict(recording=dict(previous, ticks=1)), ("take does not cover the cut",)),
        (dict(recording=dict(previous, ticks=4294967295)), ("exceeds the world limit",)),
        (dict(take="unknown"), ("unknown take",)),
    ):
        try:
            replay(**source)
        except RuntimeError as exc:
            assert all(part in str(exc) for part in parts), str(exc)[:1000]
        else:
            raise AssertionError(f"Accepted incompatible or malformed take, expected {parts}")


def seams(s):
    """A film made of two halves, and one drawn by several browsers, against the same film in one piece."""
    for turn, backend in enumerate(("native", "browser")):
        # The same plan has the same folder, so another seed for each film. With one sample
        # for each picture it changes nothing.
        seamless(s, backend, s.seed + 2 * turn)


def seamless(s, backend, seed):
    a, b, c = FPS * 4, FPS * 5, FPS * 6
    whole = s.plan([a, c], samplingSeed=seed)
    done = s.render(whole, backend=backend)
    many = whole
    if backend == "browser":
        s.client.env["ENGINE_CINEMA_BROWSER_MIB"] = "36"
        many = s.plan([a, c], samplingSeed=seed + 1)
        done = s.render(many, backend=backend)
        s.client.env.pop("ENGINE_CINEMA_BROWSER_MIB")
        assert done["profile"]["browserBatches"] >= 4, done["profile"]
    print("drawn by", backend, "in", done["profile"]["browserBatches"], "browsers", flush=True)
    halves = [s.plan([a, b], samplingSeed=seed), s.plan([b, c], samplingSeed=seed)]
    for half in halves:
        s.render(half, backend=backend)
    frames = range(a, c)
    one = sums(s.folder(whole), frames)
    two = sums(s.folder(halves[0]), range(a, b)) + sums(s.folder(halves[1]), range(b, c))
    apart_ = [f for f, x, y in zip(frames, one, two) if x != y]
    print("pictures of the halves that differ from the whole", apart_, flush=True)
    for f in apart_:
        half = halves[f >= b]
        print(f, apart(pixels(s.png(whole, f), SIZE)[0], pixels(s.png(half, f), SIZE)[0]), flush=True)
    wave = lambda plan: (s.folder(plan) / "mix.wav").read_bytes()[44:]
    joined, full = wave(halves[0]) + wave(halves[1]), wave(whole)
    assert len(joined) == len(full), (len(joined), len(full))
    one, two = array("h", full), array("h", joined)
    worst = max(range(len(one)), key=lambda i: abs(one[i] - two[i]))
    print("sound of the halves: at most", abs(one[worst] - two[worst]), "steps apart, at", worst // 2, "of", len(one) // 2, flush=True)
    several = [f for f, x, y in zip(frames, sums(s.folder(whole), frames), sums(s.folder(many), frames)) if x != y]
    print("pictures of several browsers that differ from those of one", several, flush=True)
    for f in several:
        print(f, apart(pixels(s.png(whole, f), SIZE)[0], pixels(s.png(many, f), SIZE)[0]), flush=True)
    # Byte for byte: a picture depends on nothing that was drawn before it.
    assert not apart_ and not several, "a film shows its seams"


def family(project):
    """The processes that work for a project, and all that they started, as {id: name}."""
    command = ["ps", "-axo", "pid=,ppid=,command="]
    if os.name == "nt":
        command = ["powershell", "-NoProfile", "-Command", "[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-CimInstance Win32_Process |"
                   " ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId) $($_.CommandLine)\" }"]
    rows = [r.split(None, 2) for r in subprocess.run(command, capture_output=True, text=True, encoding="utf-8", errors="replace").stdout.splitlines()]
    rows = {int(r[0]): (int(r[1]), r[2] if len(r) > 2 else "") for r in rows if len(r) > 1 and r[0].isdigit() and r[1].isdigit()}
    ours = {pid for pid, (_, line) in rows.items() if str(project) in line and pid != os.getpid()}
    while more := {pid for pid, (parent, _) in rows.items() if parent in ours} - ours:
        ours |= more
    if not ours:
        return {}
    # The last argument may be a path to a movie or scratch directory.
    # Ask the OS for the executable name instead of parsing arguments.
    if os.name == "nt":
        ids = ",".join(map(str, sorted(ours)))
        command = ["powershell", "-NoProfile", "-Command",
                   f"Get-Process -Id {ids} -ErrorAction SilentlyContinue | "
                   'ForEach-Object { "$($_.Id) $($_.ProcessName)" }']
    else:
        command = ["ps", "-o", "pid=,comm=", "-p", ",".join(map(str, sorted(ours)))]
    output = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", errors="replace").stdout
    names = {}
    for row in output.splitlines():
        parts = row.strip().split(None, 1)
        if len(parts) == 2 and parts[0].isdigit() and int(parts[0]) in ours:
            names[int(parts[0])] = Path(parts[1]).name
    return {pid: names.get(pid, "") for pid in ours}


def scratch(s):
    """What works in progress keep in the project, without the notes of jobs."""
    folder = s.files / ".engine/work"
    names = (f.name for f in folder.iterdir() if f.is_dir()) if folder.is_dir() else ()
    return sorted(set(names) - getattr(s, "before", set()))


def gone(pids, seconds=20):
    """The ones of these processes that are still there after a while."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        left = {pid for pid in pids if alive(pid)}
        if not left:
            break
        time.sleep(.3)
    return {pid: pids[pid] for pid in left}


def alive(pid):
    if os.name == "nt":
        import ctypes
        kernel = ctypes.WinDLL("kernel32")
        kernel.OpenProcess.restype = ctypes.c_void_p
        kernel.WaitForSingleObject.argtypes, kernel.CloseHandle.argtypes = [ctypes.c_void_p, ctypes.c_uint], [ctypes.c_void_p]
        handle = kernel.OpenProcess(0x100000, False, pid)
        if not handle:
            return False
        runs = kernel.WaitForSingleObject(handle, 0) == 0x102
        kernel.CloseHandle(handle)
        return runs
    try:
        os.kill(pid, 0)
    except OSError:
        return False
    return True


def opened(path, share):
    """Hold a file open as another program does. `share` is what it allows others: 1 to read, 2 to write, 4 to delete."""
    import ctypes
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateFileW.restype, kernel.CreateFileW.argtypes = ctypes.c_void_p, [ctypes.c_wchar_p, ctypes.c_uint, ctypes.c_uint, ctypes.c_void_p, ctypes.c_uint, ctypes.c_uint, ctypes.c_void_p]
    kernel.CloseHandle.argtypes = [ctypes.c_void_p]
    handle = kernel.CreateFileW(str(path), 0x80000000, share, None, 3, 0, None)
    assert handle and handle != ctypes.c_void_p(-1).value, ctypes.WinError(ctypes.get_last_error())
    return lambda: kernel.CloseHandle(handle)


def refused(s, *parts, **request):
    try:
        s(**request)
    except RuntimeError as e:
        text = str(e)
        print("refused:", text.replace("\n", " ")[:400], flush=True)
        assert all(p in text for p in parts), text
        return text
    raise AssertionError(f"nothing stopped {request}")


def traps(s):
    """A film that exists, that another program shows, that is cancelled or whose worker dies."""
    plan = s.plan([0, 48])
    s.render(plan)
    first = s("film.encode", plan=plan, format="mp4", adapter="ffmpeg")
    file, size = s.files / first["path"], lambda: hashlib.sha256(file.read_bytes()).hexdigest()
    kept = size()
    # The same request again takes the place of the first movie.
    again = s("film.encode", plan=plan, format="mp4", adapter="ffmpeg")
    assert again["path"] == first["path"] and size() == again["media"]["sha256"], again
    if os.name == "nt":
        # A player that only reads lets others read, and mostly not write or delete.
        for share in 1, 0:
            close = opened(file, share)
            try:
                refused(s, "delivery.mp4", "another program", operation="film.encode", plan=plan, format="mp4", adapter="ffmpeg")
            finally:
                close()
            assert size() == kept and scratch(s) == [], (share, scratch(s))


def stopped(s):
    """A film that is cancelled while it draws, opens its next browser or encodes, and one whose worker dies."""
    movie = lambda form, wait: s("film.direct", build=s.game["build"], recording=s.game["recording"], camera="camera", duration=4,
                                 fps=FPS, resolution=[1280, 720], format=form, waitMs=wait)
    assert movie("mp4", 600_000)["ready"]
    for form in "mp4", "webm":
        job = movie(form, 0)["job"]
        until = time.monotonic() + 120
        while not any(name.startswith("encode") for name in scratch(s)):
            assert time.monotonic() < until, s.client("job.status", job=job)
            time.sleep(.02)
        # FFmpeg needs less time for this film than it takes to list all processes.
        encoders = family(s.project) if form == "webm" else {}
        print("cancel while", form, "is encoded, with", sorted(encoders.values()), scratch(s), flush=True)
        s("job.cancel", job=job)
        left = gone(encoders)
        until = time.monotonic() + 10
        while scratch(s) and time.monotonic() < until:
            time.sleep(.1)
        left |= family(s.project)
        print("still there:", left, "and in the work folder:", scratch(s), flush=True)
        assert not left and scratch(s) == [], (left, scratch(s))
        assert s.client("job.status", job=job)["state"] == "cancelled"
    long = s.plan([0, 96], size=(1280, 720), temporal=2)
    browsers = lambda pids: sum(name.lower().startswith("node") for name in pids.values())
    for turn, how in enumerate(("cancel beside the next browser", "cancel", "kill"), 1):
        if turn == 1:
            # A browser is full after seven frames, so the next one opens at once.
            s.client.env["ENGINE_CINEMA_BROWSER_MIB"] = "100"
        job = s("film.render", plan=long, backend="browser")["id"]
        s.client.env.pop("ENGINE_CINEMA_BROWSER_MIB", None)
        until = time.monotonic() + 120
        while (s.client("job.status", job=job).get("progress") or {}).get("completed", 0) < 3 * turn:
            assert time.monotonic() < until, s.client("job.status", job=job)
            time.sleep(.3)
        pids = family(s.project)
        while turn == 1 and browsers(pids) < 2:
            assert time.monotonic() < until and s.client("job.status", job=job)["state"] == "running", "no second browser"
            pids = family(s.project)
        print(how, "with", sorted(pids.values()), scratch(s), flush=True)
        assert pids, "no worker found"
        if how != "kill":
            s("job.cancel", job=job)
        else:
            # Only the engine's own worker. The ones that it started have to notice.
            parent = next(pid for pid, name in pids.items() if name.lower().startswith(("engine", "pe")))
            os.kill(parent, 9 if os.name != "nt" else 15)
        left = gone(pids)
        print("still there:", left, "and in the work folder:", scratch(s), flush=True)
        assert not left, left
        if how != "kill":
            assert scratch(s) == [], scratch(s)
            assert s.client("job.status", job=job)["state"] == "cancelled"
    # What was finished stays, and the job goes on from there under another worker.
    report = await_build(s.client, dict(id=job, state="running"), 900)
    assert report["state"] == "succeeded", str(report)[:2000]
    report = report["result"]
    print("went on with", report["reusedFrames"], "frames, drew", report["renderedFrames"], flush=True)
    assert report["reusedFrames"] >= 6 and s.client("film.verify", plan=long)["valid"]
    assert scratch(s) == [], scratch(s)


PARTS = dict(vulkan=stills("vulkan", "native"), dx12=stills("dx12", "native"), browser=stills("browser", "browser"),
             interface=interface, sound=sound, recordings=recordings, seams=seams, traps=traps, stopped=stopped)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    opt = parser.parse_args()
    for name in FFMPEG, FFPROBE:
        assert shutil.which(name), f"{name} is not installed"
    with workplace(opt.out, "whole-film-") as out:
        client = Client(opt.engine.resolve(), out / "state")
        client.env.pop("ENGINE_SOCKET", None)
        project, kept = out / "Film für 灯", out / "game.json"
        if not kept.is_file():
            kept.write_text(json.dumps(author(client, project, SECONDS + 1)))
        game = json.loads(kept.read_text())
        client.session = game["session"]
        only = os.environ.get("WHOLE_FILM_ONLY")
        for name in only.split(",") if only else PARTS:
            if name:
                start = time.monotonic()
                PARTS[name](Studio(client, out, game, project))
                print(name, "passed in", round(time.monotonic() - start), "s", flush=True)


if __name__ == "__main__":
    main()
