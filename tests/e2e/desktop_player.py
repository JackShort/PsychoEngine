"""Desktop player checks: export.native, digest parity with the headless runner, and a windowed run.
It also exports tests/fixtures/bell-yard with `pe export --target native`, plays its routes in the
exported player and plays it in a window with sound, and checks game and default icons. With a
window it also plays streamed ADPCM music, and, under graphMix.spatial, positional clips placed
through the stream with live occlusion.

Needs a player built by scripts/native.sh. DESKTOP_PLAYER names another one.
DESKTOP_WINDOW=0 skips the part that opens a window. With --browser the
same route also runs in Chromium. DESKTOP_PROOF names a file for the report.
"""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import wave
import zlib
import sys as _sys; _sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import ROOT, bell_yard, fixture

PLAYER = Path(os.environ.get("DESKTOP_PLAYER") or
              ROOT/"target/native"/("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player"))
AUDIO = dict(
    cues={"bed": {"file": "source", "bus": "music"}},
    graphs={"blip": dict(duration=.2, nodes=[dict(id="tone", type="oscillator", hz=440)])})
# Every recorded command moves authoritative state, so a digest proves that
# the window delivered the same inputs at the same ticks.
CONTROLS = dict(move=True, actions=[dict(id="fire", label="Fire", mouse=0)])
SCRIPT = r"""@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let cs = std.json.Cursor.new(state)
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    let presses = cs.i64_or("presses", 0i64) catch { _ => 0i64 }
    let last = cs.i64_or("last", 0i64) catch { _ => 0i64 }
    let travel = cs.f64_or("travel", 0.0f64) catch { _ => 0.0f64 }
    let prev_fire = cs.bool_or("prevFire", false) catch { _ => false }
    let fire = ci.bool_or("fire", false) catch { _ => false }
    let mx = ci.f64_or("move_x", 0.0f64) catch { _ => 0.0f64 }
    let fired = fire && !prev_fire
    if fired {
        presses += 1i64
        last = tick
    }
    travel += mx
    let snd = std.bytes.Bytes.with_capacity(32u64)
    let has_snd = false
    if fired {
        snd.push_str("\"blip\"")
        has_snd = true
    }
    if tick == 2i64 {
        if has_snd {
            snd.push_str(",")
        }
        snd.push_str("\"bed\"")
    }
    let s_txt = snd.into_str_lossy()
    .Ok("{\"state\":{\"presses\":${presses},\"last\":${last},\"travel\":${travel},\"prevFire\":${fire}},\"sounds\":[${s_txt}]}")
}
"""
# Under graphMix.spatial the bank's stream returns five more lanes, for its 3D
# voices, which the player adds after its room send.
SPATIAL = dict(
    graphs={"hum": {"continuous": True, "gain": .3, "nodes": [dict(id="n", type="oscillator", hz=330)]}},
    graphMix={"spatial": {"distance": {"model": "linear", "min": 1, "max": 10000, "rolloff": 0}, "air": 0}})
SPATIAL_SCRIPT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if tick == 2i64 {
        return .Ok("{\"state\":{},\"sounds\":[{\"cue\":\"hum\",\"instance\":\"h\",\"at\":[0,2,0]}]}")
    }
    .Ok("{\"state\":{}}")
}
"""
# Live occlusion: one clip
# inside a shell of six static slabs, one mirrored across the view in the
# open, one to the listener's right, a game event that play.audio.events maps
# to a clip in the shell, then a sustained voice in the shell.
SHELL = [("x", [1.5, 0, 0], [0.1, 1.6, 1.6]), ("y", [0, 1.5, 0], [1.6, 0.1, 1.6]), ("z", [0, 0, 1.5], [1.6, 1.6, 0.1])]
OCCLUDED = {
    "reverb": 0,
    "graphs": {
        "hiss": {"duration": 0.3, "gain": 0.15, "fade": 0.005, "nodes": [{"id": "n", "type": "noise", "seed": 3}]},
        "hum": {"continuous": True, "gain": 0.3, "nodes": [{"id": "n", "type": "oscillator", "hz": 330}]},
    },
    "graphMix": {"spatial": {
        "distance": {"model": "linear", "min": 1, "max": 10000, "rolloff": 0}, "air": 0,
        "occlusion": {"default": {"transmission": 0.2, "lowpass": 1000}}}},
}
TICKS = {"boxed": 30, "open": 80, "side": 130, "knock": 180, "hum": 230, "stop": 280, "end": 295}
OCCLUDED_SCRIPT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    if tick == %(boxed)di64 {
        return .Ok("{\"sounds\":[{\"cue\":\"hiss\",\"id\":\"boxed\",\"at\":%(BOXED)s}]}")
    }
    if tick == %(open)di64 {
        return .Ok("{\"sounds\":[{\"cue\":\"hiss\",\"id\":\"open\",\"at\":%(OPEN)s}]}")
    }
    if tick == %(side)di64 {
        return .Ok("{\"sounds\":[{\"cue\":\"hiss\",\"id\":\"side\",\"at\":%(SIDE)s}]}")
    }
    if tick == %(knock)di64 {
        return .Ok("{\"events\":[{\"kind\":\"knock\"}]}")
    }
    if tick == %(hum)di64 {
        return .Ok("{\"sounds\":[{\"cue\":\"hum\",\"instance\":\"h\",\"at\":%(BOXED)s}]}")
    }
    if tick == %(stop)di64 {
        return .Ok("{\"sounds\":[{\"stop\":\"h\"}]}")
    }
    .Ok("{}")
}
"""
BROWSER_ONLY = (".mjs", ".js", ".wasm", ".css", ".svg", ".html", ".woff2")


def author(p):
    raw = struct.pack("<24000h", *(round(8192*math.sin(i*math.tau*330/48000)) for i in range(24000)))
    source = p.root/"assets"/"probe.wav"
    source.parent.mkdir(exist_ok=True)
    with wave.open(str(source), "wb") as f:
        f.setparams((1, 2, 48000, 0, "NONE", ""))
        f.writeframes(raw)
    base = p.call("session.attach")["revision"]
    rev = p.call("asset.import", base=base, path="assets/probe.wav", id="source", settings={"cue": "bed"},
                 author="local test", distribute=True, license="original generated tone", requestKey="wav")["revision"]
    ops = [dict(op="game.set", field="play.audio", value=AUDIO),
           dict(op="game.set", field="play.controls", value=CONTROLS),
           dict(op="game.set", field="play.sdk", value=dict(version=1, actorView="none")),
           dict(op="script.set", id="game", source=SCRIPT)]
    return p.call("scene.patch", base=rev, ops=ops, requestKey="author")["revision"]


def icon_png(w, h):
    """A plain RGBA PNG, wider than tall, so the export has to square it."""
    rows = b"".join(b"\0" + b"".join(bytes([255, x * 255 // w, y * 255 // h, 255]) for x in range(w)) for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def check_menu_layer(menu, menu_path, playing_path):
    """Bell Yard draws an amber Start button in points, then removes it during play."""
    from output_switch import png

    nodes = {e["id"]: e["bounds"] for e in menu["ui"]["semantics"]}
    viewport, button = nodes["menu"], nodes["begin"]
    assert viewport["width"] > 0 and viewport["height"] > 0
    assert button["width"] > 0 and button["height"] > 0

    def amber_samples(path):
        w, h, n, rows = png(path)
        # The script sizes the window in points. On a Retina display the PNG
        # is twice as wide and tall. Ignore the focus outline and sample the
        # interior, including the label so a blank rectangle cannot pass.
        count = 0
        for i in range(16):
            y = int((button["y"] + button["height"] * (0.1 + 0.8 * i / 15)) * h / viewport["height"])
            for j in range(16):
                x = int((button["x"] + button["width"] * (0.1 + 0.8 * j / 15)) * w / viewport["width"])
                r, g, b = rows[y][n*x:n*x+3]
                if max(abs(r-224),abs(g-160),abs(b-64)) <= 4:
                    count += 1
        return count

    shown, removed = amber_samples(menu_path), amber_samples(playing_path)
    assert 150 < shown < 255, ("Start button pixels disagree with UI bounds", button, shown)
    assert removed < 16, ("menu remained over the HUD", removed)
    return dict(buttonSamples=shown,remainingSamples=removed)


def inspect_menu(binary, work, name):
    """Start an exported player, read its first menu state and close."""
    work.mkdir(parents=True, exist_ok=True)
    (work/"menu.json").write_text(json.dumps([{"wait": {"phase": "menu"}}, {"wait": {"frames": 3}},
                                               {"inspect": name}, {"exit": True}]))
    proc = subprocess.run([str(binary), "--audio", "null", "--data", str(work/"data"), "--script", str(work/"menu.json")],
                          capture_output=True, text=True, timeout=240, cwd=work)
    assert not proc.returncode, proc.stderr[-2000:]
    return json.loads((work/name).read_text())


def player(*args, timeout=240):
    proc = subprocess.run([str(PLAYER), *map(str, args)], capture_output=True, text=True, timeout=timeout)
    assert not proc.returncode, (args, proc.stdout[-800:], proc.stderr[-3000:])
    return proc


def exported(p, rev):
    """The native export holds the player, the sealed game files and nothing for a page."""
    p.export(rev)
    web = json.loads((p.base/"manifest.json").read_text())
    out = p.call("export.native", build=p.build, path="dist/desktop", requestKey="native")
    again = p.call("export.native", build=p.build, path="dist/desktop", requestKey="native")
    assert out == again, "a repeated export returns its first receipt"
    folder = Path(out["path"])
    binary = Path(out["executable"])
    assert binary.parent == folder and os.access(binary, os.X_OK), out
    # On Windows the export adds the game's icon and name after the player's own bytes.
    assert out["playerSha256"] == sha256(binary.read_bytes())
    if os.name == "nt":
        assert binary.stat().st_size > PLAYER.stat().st_size
    else:
        assert binary.read_bytes() == PLAYER.read_bytes()
    assert (folder/"THIRD-PARTY-NOTICES.txt").read_text().startswith("PsychoEngine desktop player")
    manifest = json.loads((folder/"content/manifest.json").read_text())
    assert manifest["kind"] == "local-native" and manifest["build"] == p.build == web["build"]
    names = set(manifest["files"])
    assert {"world.json", "interface.pui", "orders.venom"} <= names, sorted(names)
    assert not [n for n in names if n.endswith(BROWSER_ONLY)], sorted(names)
    assert names == {n for n in web["files"] if not n.endswith(BROWSER_ONLY)}
    for name, item in manifest["files"].items():
        assert item["sha256"] == web["files"][name]["sha256"], name
    on_disk = {str(f.relative_to(folder/"content")).replace(os.sep, "/").removesuffix(".br")
               for f in (folder/"content").rglob("*") if f.is_file()}
    assert on_disk == names | {"manifest.json"}, on_disk ^ names
    p.call("export.native", build=p.build, path="outside", requestKey="outside", reject="dist")
    assert out["icon"] == "default" and "desktop/icon.png" not in names
    return folder, binary, out


def icons(p):
    """A game icon travels in the content folder. Without one the player shows the PsychoEngine seal.
    On macOS the export can also be an application bundle with the icon in its icon family."""
    (p.root/"assets").mkdir(exist_ok=True)
    (p.root/"assets"/"icon.png").write_bytes(icon_png(96, 64))
    mac = sys.platform == "darwin"
    out = p.call("export.native", build=p.build, path="dist/desktop-icon", icon="assets/icon.png", app=mac, requestKey="native-icon")
    assert out["icon"] == "game", out
    folder = Path(out["path"])
    if mac:
        app = Path(out["app"])
        assert app.parent == folder and app.suffix == ".app", out
        assert Path(out["executable"]) == app/"Contents/MacOS"/app.stem
        content = app/"Contents/Resources/content"
        family = (app/"Contents/Resources/icon.icns").read_bytes()
        assert family[:4] == b"icns" and int.from_bytes(family[4:8], "big") == len(family)
        members, at = set(), 8
        while at < len(family):
            members.add(family[at:at+4].decode())
            at += int.from_bytes(family[at+4:at+8], "big")
        assert members == {"icp4", "icp5", "ic07", "ic08", "ic09", "ic10", "ic11", "ic12", "ic13", "ic14"}, members
        plist = (app/"Contents/Info.plist").read_text()
        assert "<string>%s</string>" % app.stem in plist and "icon.icns" in plist
        assert (folder/"THIRD-PARTY-NOTICES.txt").is_file() and (app/"Contents/Resources/THIRD-PARTY-NOTICES.txt").is_file()
        # Its signature covers every file, or macOS calls a downloaded copy damaged.
        subprocess.run(["codesign", "--verify", "--strict", str(app)], check=True)
        assert out["playerSha256"] == sha256(Path(out["executable"]).read_bytes()) and "sealed" not in str(out.get("warnings")), out
    else:
        content = folder/"content"
    manifest = json.loads((content/"manifest.json").read_text())
    entry = manifest["files"]["desktop/icon.png"]
    assert manifest["icon"] == "desktop/icon.png" and entry["sha256"] == sha256((content/"desktop/icon.png").read_bytes())
    head = (content/"desktop/icon.png").read_bytes()[16:24]
    assert struct.unpack(">II", head) == (96, 96), "the icon is squared"
    p.call("export.native", build=p.build, path="dist/desktop-bad", icon="game.json", requestKey="bad-icon", reject="PNG")
    state = inspect_menu(Path(out["executable"]), p.temp/"icon-run", "icon.json")
    assert state["icon"] == "game" and state["phase"] == "menu", state
    return dict(icon=out["icon"], app=out.get("app"), files=out["files"])


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def example(p, window):
    """tests/fixtures/bell-yard through `pe export --target native`: its routes reach the headless
    digests in the exported player, and a window run plays the game's own sounds."""
    project = bell_yard(p.temp/"bell-yard")
    run = lambda *a: json.loads(subprocess.run([str(p.binary), *map(str, a)], capture_output=True, text=True,
                                               env=p.env, cwd=ROOT, timeout=600, check=True).stdout)
    out = run("export", project, "--target", "native", "--output", "dist/native")
    binary = Path(out["executable"])
    assert out["icon"] == "default" and binary.is_file(), out
    report = dict(build=out["build"], routes={})
    for route in sorted((project/"routes").glob("*.json")):
        headless = run("dev.route", project, "--route", route.stem)
        file = p.temp/("bell-yard-%s.json" % route.stem)
        proc = subprocess.run([str(binary), "--route", str(route), "--report", str(file)], capture_output=True, text=True, timeout=300)
        assert not proc.returncode, proc.stderr[-2000:]
        desktop = json.loads(file.read_text())
        assert headless["verdict"] == desktop["verdict"] == "pass", (headless["verdict"], desktop["verdict"])
        assert desktop["digest"] == headless["status"]["digest"] and desktop["tick"] == headless["status"]["tick"], route
        assert desktop["restored"] and all(c["match"] for c in desktop["checkpoints"])
        report["routes"][route.stem] = desktop["digest"]
    if not window:
        return report
    work = p.temp/"bell-yard-window"
    work.mkdir()
    steps = [
        {"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"inspect": "menu.json", "capture": "menu.png"},
        {"tap": "Enter"}, {"wait": {"phase": "playing"}},
        {"key": "Space", "down": True}, {"wait": {"tick": 43}}, {"key": "Space", "down": False},
        {"wait": {"tick": 120}}, {"wait": {"frames": 30}},
        {"inspect": "end.json", "capture": "end.png"}, {"record": "played.json"}, {"exit": True}]
    (work/"script.json").write_text(json.dumps(steps))
    proc = subprocess.run([str(binary), "--size", "960x540", "--data", str(work/"data"), "--audio-dump", str(work/"mix.wav"),
                           "--script", str(work/"script.json")], capture_output=True, text=True, timeout=300, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    menu, end = (json.loads((work/n).read_text()) for n in ("menu.json", "end.json"))
    assert menu["icon"] == "default" and not end["errors"], end["errors"]
    report["menu"] = check_menu_layer(menu, work/"menu.png", work/"end.png")
    assert end["hud"]["play"]["attempts"] >= 1, end["hud"]
    assert end["audio"]["scheduled"] >= 2, end["audio"]
    with wave.open(str(work/"mix.wav")) as f:
        samples = struct.unpack("<%dh" % (f.getnframes()*2), f.readframes(f.getnframes()))
    peak = max(map(abs, samples), default=0)
    assert peak > 300, "the example game is silent"
    assert (work/"end.png").stat().st_size > 2000
    played = json.loads((work/"played.json").read_text())
    report.update(tick=played["tick"], digest=played["digest"], scheduled=end["audio"]["scheduled"], peak=peak)
    return report


def routes(p, rev, binary):
    """One route through the engine's runner, the desktop player and, when asked, a browser."""
    # One whole number is spelled 1.0, which a browser would write as 1.
    levels = [(3, {"fire": 1.0}), (4, {}), (40, {"moveX": 1}), (41, {"moveX": 1, "fire": 1}),
              (42, {"moveX": 1}), (120, {"moveX": -0.5}), (150, {})]
    route = dict(ticks=180, seat=0, commands=[
        dict(tick=t, action="input", id="axes-%d" % t, input=v) for t, v in levels])
    native = p.call("route.play", build=p.build, route=route, requestKey="route-native")
    assert native["verdict"] == "pass", native
    desktop = p.call("route.play", build=p.build, route=route, runner="desktop", requestKey="route-desktop")
    names = {c["assert"]: c for c in desktop["checks"]}
    assert desktop["verdict"] == "pass" and all(c["pass"] for c in desktop["checks"]), desktop
    assert {"native.status", "native.receipts", "native.recording"} <= set(names), names
    # The exported executable finds its own content and plays the same route.
    file, report = p.temp/"route.json", p.temp/"route-report.json"
    file.write_text(json.dumps(route))
    proc = subprocess.run([str(binary), "--route", str(file), "--report", str(report)],
                          capture_output=True, text=True, timeout=240)
    assert not proc.returncode, proc.stderr[-2000:]
    direct = json.loads(report.read_text())
    assert direct["verdict"] == "pass" and direct["restored"] and all(c["match"] for c in direct["checkpoints"])
    # The live authoring run is a third, independent path to the same state.
    run = p.call("run.start", revision=rev, seat=0, requestKey="start")["run"]
    tick = 0
    for item in route["commands"]:
        if item["tick"] > tick + 1:
            p.call("run.step", run=run, ticks=item["tick"]-1-tick, expectedTick=tick, requestKey="to-%d" % item["tick"])
            tick = item["tick"]-1
        queued = p.call("run.input", run=run, expectedTick=tick, requestKey=item["id"],
                        command={k: v for k, v in item.items() if k != "tick"})
        assert queued["scheduled"] == item["tick"], queued
    live = p.call("run.step", run=run, ticks=route["ticks"]-tick, expectedTick=tick, requestKey="end")
    assert live["tick"] == direct["tick"] == 180
    assert live["digest"] == direct["digest"] == direct["recording"]["digest"], (live["digest"], direct["digest"])
    out = dict(route=route, digest=direct["digest"], checks=desktop["checks"], platform=direct["platform"])
    return out


def browser_route(p, route):
    out = p.call("route.play", build=p.build, route=route, runner="browser", requestKey="route-browser")
    assert out["verdict"] == "pass" and all(c["pass"] for c in out["checks"]), out
    return out["checks"]


def windowed(p, folder, binary):
    """Open the exported game, play it with scripted devices, and replay its inputs headless."""
    work = p.temp/"window"
    work.mkdir()
    steps = [
        {"wait": {"phase": "menu"}}, {"wait": {"frames": 10}},
        {"inspect": "menu.json", "capture": "menu.png"},
        {"key": "Enter", "down": True}, {"key": "Enter", "down": False},
        {"wait": {"phase": "playing"}}, {"wait": {"tick": 20}},
        {"tap": "Space"},
        {"wait": {"tick": 40}},
        {"key": "KeyD", "down": True}, {"wait": {"tick": 60}}, {"key": "KeyD", "down": False},
        # A button already held when a controller appears is ignored until released.
        {"pad": {"buttons": [0], "axes": [0, 0, 0, 0]}}, {"wait": {"frames": 6}},
        {"pad": {"buttons": [1], "axes": [0, 0, 0, 0]}}, {"wait": {"frames": 6}},
        {"pad": {"buttons": [0], "axes": [-1, 0, 0, 0]}}, {"wait": {"frames": 12}},
        {"pad": {"buttons": [0], "axes": [0, 0, 0, 0]}}, {"wait": {"frames": 6}},
        {"click": [480, 300]},
        # A covered or slow window can already be past tick 120. Give
        # the click and its release time to reach the recording before pause.
        {"wait": {"tick": 120, "frames": 6}},
        {"record": "played.json", "inspect": "play.json"},
        {"capture": "play.png"},
        {"tap": "Escape"},
        {"wait": {"phase": "paused"}}, {"wait": {"node": "save"}},
        {"record": "at-save.json"},
        {"press": "save"}, {"wait": {"ms": 1500}},
        {"inspect": "paused.json"},
        {"exit": True}]
    (work/"script.json").write_text(json.dumps(steps))
    def launch(script, *audio):
        proc = subprocess.run([str(binary), "--size", "960x540", "--data", str(work/"data"), *audio,
                               "--script", str(work/script)], capture_output=True, text=True, timeout=300, cwd=work)
        assert not proc.returncode, proc.stderr[-4000:]
    launch("script.json", "--audio-dump", str(work/"mix.wav"))
    # A second launch finds the save and continues it from a click on the menu.
    (work/"again.json").write_text(json.dumps([
        {"wait": {"node": "load"}}, {"press": "load"}, {"wait": {"phase": "playing"}}, {"wait": {"frames": 20}},
        {"record": "restored.json"}, {"exit": True}]))
    launch("again.json", "--audio", "null")
    read = lambda name: json.loads((work/name).read_text())
    saved, restored = read("at-save.json"), read("restored.json")
    assert read("menu.json")["icon"] == "default"
    assert read("paused.json")["persistence"] == dict(mode="persistent", slot="local", tick=saved["tick"], generation=1, index=0)
    assert restored["recording"]["inputs"] == saved["recording"]["inputs"] and restored["tick"] > saved["tick"]
    resumed = dict(seat=0, seed=restored["recording"]["seed"], recording=restored["recording"],
                   expect={"digest": restored["digest"]})
    assert p.call("route.play", build=p.build, route=resumed, requestKey="resumed")["verdict"] == "pass"
    menu, play, paused, played = read("menu.json"), read("play.json"), read("paused.json"), read("played.json")
    display = menu["display"]
    assert display["windowMode"] == "windowed" and "windowed" in display["windowModes"], display
    assert not display["windowPending"] and not display["windowError"], display
    assert all(s["input"]["cursor"]["simulated"] for s in (menu, play, paused))
    assert menu["phase"] == "menu" and menu["ui"]["backend"] == "wgpu" and not menu["errors"], menu["errors"]
    assert play["phase"] == "playing" and paused["phase"] == "paused" and not paused["errors"], paused["errors"]
    assert (work/"menu.png").stat().st_size > 2000 and (work/"play.png").stat().st_size > 2000
    assert played["tick"] >= 120 and played["digest"] == played["recording"]["digest"]
    # JavaScript reads 1.0 and writes 1, which would change the recording's fingerprint.
    assert not re.search(r"[:,\[]-?\d+\.0[,}\]]", (work/"played.json").read_text())
    inputs = [c["input"] for c in played["recording"]["inputs"]]
    # Space, the first controller button and a left click each fire once. D
    # and the left stick move in opposite directions. A press that lasts two
    # ticks takes two entries, for only the first says when it began.
    held = [i.get("fire") == 1 for i in inputs]
    assert sum(now and not before for before, now in zip([False, *held], held)) == 3, inputs
    assert {i.get("moveX") for i in inputs} >= {1, -1}, inputs
    assert play["input"]["padConnected"] and play["hud"]["tick"] == play["tick"]
    # A headless run that is handed only the window's inputs arrives at its digest.
    replay = dict(seat=played["recording"]["seat"], seed=played["recording"]["seed"],
                  recording=played["recording"], expect={"digest": played["digest"]})
    again = p.call("route.play", build=p.build, route=replay, requestKey="replay-native")
    assert again["verdict"] == "pass" and again["status"]["tick"] == played["tick"], again
    desktop = p.call("route.play", build=p.build, route=replay, runner="desktop", requestKey="replay-desktop")
    assert desktop["verdict"] == "pass" and all(c["pass"] for c in desktop["checks"]), desktop
    with wave.open(str(work/"mix.wav")) as f:
        assert f.getframerate() == 48000 and f.getnchannels() == 2
        samples = struct.unpack("<%dh" % (f.getnframes()*2), f.readframes(f.getnframes()))
    peak = max(map(abs, samples), default=0)
    audio = play["audio"]
    return dict(tick=played["tick"], digest=played["digest"], inputs=len(inputs), peak=peak,
                saved=saved["tick"], resumed=restored["tick"],
                frames=len(samples)//2, audio={k: audio.get(k) for k in ("state", "scheduled", "loudest", "errors")},
                replay=again["checks"], desktop=desktop["checks"])


def spatial(p, rev):
    """A positional continuous voice under graphMix.spatial plays through the stream's 3D lanes."""
    ops = [dict(op="game.set", field="play.audio", value=SPATIAL), dict(op="script.set", id="game", source=SPATIAL_SCRIPT)]
    rev = p.call("scene.patch", base=rev, ops=ops, requestKey="spatial")["revision"]
    job = p.call("build.create", revision=rev, requestKey="spatial-build")
    build = p.wait_job(job["id"])["build"]
    out = p.call("export.native", build=build, path="dist/desktop-spatial", requestKey="native-spatial")
    work = p.temp/"spatial"
    work.mkdir()
    (work/"script.json").write_text(json.dumps([
        {"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"key": "Enter", "down": True}, {"key": "Enter", "down": False},
        {"wait": {"phase": "playing"}}, {"wait": {"tick": 90}}, {"inspect": "spatial.json"}, {"exit": True}]))
    proc = subprocess.run([out["executable"], "--size", "640x360", "--data", str(work/"data"), "--audio-dump", str(work/"mix.wav"),
                           "--script", str(work/"script.json")], capture_output=True, text=True, timeout=300, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    audio = json.loads((work/"spatial.json").read_text())["audio"]
    stream = audio["graphs"]["continuous"]
    assert stream["ready"], stream
    assert not audio["errors"], audio["errors"]
    with wave.open(str(work/"mix.wav")) as f:
        samples = struct.unpack("<%dh" % (f.getnframes()*2), f.readframes(f.getnframes()))
    peak = max(map(abs, samples), default=0)
    assert peak > 300, "the spatial mix is silent"
    # The last second holds only the 330 Hz voice. Lanes read at the wrong
    # stride would scramble it.
    left = samples[-2*48000::2]
    rising = sum(1 for a, b in zip(left, left[1:]) if a < 0 <= b)
    assert 315 <= rising <= 345, "the spatial voice plays at %d Hz" % rising
    return dict(build=build, peak=peak, hz=rising, late=stream["late"])


def play_native(p, rev, name, steps):
    """Build and export a revision, then play it in a window with the mix dumped."""
    job = p.call("build.create", revision=rev, requestKey=name+"-build")
    build = p.wait_job(job["id"])["build"]
    out = p.call("export.native", build=build, path="dist/desktop-"+name, requestKey="native-"+name)
    work = p.temp/name
    work.mkdir()
    (work/"script.json").write_text(json.dumps([
        {"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"key": "Enter", "down": True}, {"key": "Enter", "down": False},
        {"wait": {"phase": "playing"}}, *steps, {"exit": True}]))
    proc = subprocess.run([out["executable"], "--size", "640x360", "--data", str(work/"data"), "--audio-dump", str(work/"mix.wav"),
                           "--script", str(work/"script.json")], capture_output=True, text=True, timeout=300, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    with wave.open(str(work/"mix.wav")) as f:
        assert f.getframerate() == 48000 and f.getnchannels() == 2
        samples = struct.unpack("<%dh" % (f.getnframes()*2), f.readframes(f.getnframes()))
    return build, work, samples


def streamed(p):
    """Music imported with settings.stream stays block ADPCM and plays at its pitch, looping."""
    rev = p.call("session.attach")["revision"]
    # Two seconds of 220 Hz at 22,050 Hz. At pitch 1.5 the bed plays 330 Hz.
    raw = struct.pack("<44100h", *(round(8192*math.sin(i*math.tau*220/22050)) for i in range(44100)))
    with wave.open(str(p.root/"assets"/"song.wav"), "wb") as f:
        f.setparams((1, 2, 22050, 0, "NONE", ""))
        f.writeframes(raw)
    rev = p.call("asset.import", base=rev, path="assets/song.wav", id="song", settings={"stream": True},
                 author="local test", distribute=True, license="original generated tone", requestKey="song")["revision"]
    streamed_script = r"""@deterministic
pub fn step(_state: str, _input: str) -> Result<str, str> {
    .Ok("{\"state\":{}}")
}
"""
    ops = [dict(op="game.set", field="play.audio", value={"music": {"file": "song", "pitch": 1.5}}),
           dict(op="script.set", id="game", source=streamed_script)]
    rev = p.call("scene.patch", base=rev, ops=ops, requestKey="streamed")["revision"]
    build, work, samples = play_native(p, rev, "streamed", [{"wait": {"tick": 240}}, {"inspect": "streamed.json"}])
    audio = json.loads((work/"streamed.json").read_text())["audio"]
    assert not audio["errors"], audio["errors"]
    assert [(s["id"], s["channels"], s["frames"], s["rate"]) for s in audio["streams"]] == [("song", 1, 44100, 22050)], audio["streams"]
    assert audio["streams"][0]["windowBytes"] == 44100*4 and "song" not in audio["files"], audio
    assert [v["name"] for v in audio["active"]] == ["song"], audio["active"]
    # The last second is past the loop point.
    left = samples[-2*48000::2]
    rising = sum(1 for a, b in zip(left, left[1:]) if a < 0 <= b)
    peak = max(map(abs, left))
    assert 325 <= rising <= 335 and peak > 2000, "the streamed bed plays at %d Hz, peak %d" % (rising, peak)
    return dict(build=build, hz=rising, peak=peak, stream=audio["streams"][0])


def edited(p):
    """A live swap to a build without a parameter, taken back, applied again and taken back once more."""
    rev = p.call("session.attach")["revision"]
    source = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let params_c = ci.field("params") catch { _ => std.json.Cursor.new("{}") }
    let glow_c = params_c.field("glow") catch { _ => std.json.Cursor.new("null") }
    let glow_raw = std.text.from_utf8_lossy(glow_c.raw() catch { _ => "null" })
    .Ok("{\"state\":{},\"ui\":{\"glow\":${glow_raw}}}")
}
"""
    glow = {"glow": {"type": "number", "default": 1, "min": 0, "max": 10}}
    play = {"state": {}, "sdk": {"version": 1}, "controls": {"move": False, "actions": []}}
    ops = [dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=source)]
    plain = p.call("scene.patch", base=rev, ops=ops, requestKey="edited-plain")["revision"]
    job = p.call("build.create", revision=plain, requestKey="edited-plain-build")
    without = p.wait_job(job["id"])["build"]
    target = p.call("export.native", build=without, path="dist/desktop-edited-plain", requestKey="native-edited-plain")["path"]
    ops = [dict(op="game.set", field="play.params", value=glow)]
    rev = p.call("scene.patch", base=plain, ops=ops, requestKey="edited")["revision"]
    steps, names = [{"swap": "SELF", "params": {"glow": 2.5}}], ["set", "gone", "back", "again", "last"]
    for name, step in zip(names, [None, {"swap": target}, {"rollback": True}, {"redo": True}, {"rollback": True}]):
        steps += [step] if step else []
        steps += [{"wait": {"ms": 300, "frames": 5}}, {"inspect": name+".json"}]
    steps[0]["swap"] = str(p.root/"dist/desktop-edited")
    with_glow, work, _ = play_native(p, rev, "edited", steps)
    seen = [json.loads((work/(name+".json")).read_text()) for name in names]
    assert not seen[-1]["errors"], seen[-1]["errors"]
    assert [s["build"] for s in seen] == [with_glow, without, with_glow, without, with_glow], [s["build"] for s in seen]
    values = [s["hud"]["play"]["glow"] for s in seen]
    assert values == [2.5, None, 2.5, None, 2.5], values
    flags = [(s["liveSwap"].get("rolledBack"), s["liveSwap"].get("redone"), s["liveSwap"]["canRollback"], s["liveSwap"]["canRedo"]) for s in seen]
    assert flags[1:] == [(None, None, True, False), (True, None, True, True), (None, True, True, False), (True, None, True, True)], flags
    return dict(builds=[with_glow, without], glow=values)


def occluded(p):
    """Positional clips go through the spatial stream, and a probe beside the game measures them."""
    rev = p.call("session.attach")["revision"]
    base = [
        {"op": "game.set", "field": "play", "value": {"state": {}, "sdk": {"version": 1},
                                                      "controls": {"move": False, "actions": []}, "audio": OCCLUDED}},
        {"op": "game.set", "field": "environment.vegetation", "value": 0},
        {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
    ]
    rev = p.call("scene.patch", base=rev, ops=base, requestKey="occluded-stage")["revision"]
    run = p.call("run.start", revision=rev, seat=0, requestKey="occluded-look")["run"]
    p.call("run.step", run=run, expectedTick=0, ticks=TICKS["end"], requestKey="occluded-advance")
    camera = p.call("play.inspect", run=run)["camera"]
    eye, target = camera["eye"], camera["target"]
    fx, fz = target[0]-eye[0], target[2]-eye[2]
    n = math.hypot(fx, fz)
    forward, right = [fx/n, 0, fz/n], [-fz/n, 0, fx/n]
    place = lambda ahead, across: [round(eye[i]+ahead*forward[i]+across*right[i], 4) for i in range(3)]
    a = math.radians(25)
    spots = {"BOXED": place(9*math.cos(a), 9*math.sin(a)), "OPEN": place(9*math.cos(a), -9*math.sin(a)), "SIDE": place(0, 7)}
    source = OCCLUDED_SCRIPT % {**TICKS, **{k: json.dumps(v) for k, v in spots.items()}}
    ops = [{"op": "script.set", "id": "game", "source": source},
           {"op": "game.set", "field": "play.audio", "value": {**OCCLUDED, "events": {"game.knock": {"cue": "hiss", "at": spots["BOXED"]}}}}]
    for name, offset, half in SHELL:
        for sign in (-1, 1):
            at = [spots["BOXED"][i]+sign*offset[i] for i in range(3)]
            ops.append({"op": "create", "id": "slab-"+name+("a" if sign < 0 else "b"), "at": at, "components": {
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": half}}}})
    rev = p.call("scene.patch", base=rev, ops=ops, requestKey="occluded-game")["revision"]
    build, work, samples = play_native(p, rev, "occluded", [
        {"wait": {"tick": TICKS["stop"]-2}}, {"inspect": "hum.json"},
        {"wait": {"tick": TICKS["end"]+20}}, {"inspect": "end.json"}])
    hum, end = (json.loads((work/n).read_text())["audio"] for n in ("hum.json", "end.json"))
    assert not end["errors"], end["errors"]
    stream = end["graphs"]["continuous"]
    assert stream["ready"] and stream["state"]["starts"] == 5 and stream["state"]["dropped"] == 0, stream
    # Every positional clip played in the stream, none through the mixer's own panner.
    rows = [r for r in end["history"] if r.get("placed")]
    assert [r["instance"] for r in rows] == ["v0", "v1", "v2", "v3"], end["history"]
    assert all(r["cue"] == "hiss" and not r["continuous"] and abs(r["duration"]-0.3) < 1e-6 for r in rows), rows
    assert not end["graphs"]["history"] and not end["graphs"]["active"], end["graphs"]
    # The sustained voice in the shell was measured too, live.
    voice = next(v for v in hum["graphs"]["continuous"]["state"]["active"] if v["instance"] == "h")
    assert voice["obstruction"][0] <= 0.2+1e-4, voice
    # Each clip, whole, from the dumped mix.
    def clip(row):
        start = round(row["time"]*48000)
        frames = samples[2*start:2*(start+round((row["duration"]+0.05)*48000))]
        left, right = frames[0::2], frames[1::2]
        mono = [l+r for l, r in zip(left, right)]
        energy = lambda d: sum(x*x for x in d) or 1
        rough = sum((b-a)**2 for a, b in zip(mono, mono[1:]))/energy(mono)
        return dict(left=energy(left), right=energy(right), both=energy(mono), rough=rough)
    clips = dict(zip(["boxed", "open", "side", "knock"], map(clip, rows)))
    for name in ("boxed", "knock"):
        assert clips["open"]["both"] > 10*clips[name]["both"], clips
        assert clips[name]["rough"] < 0.5*clips["open"]["rough"], clips
    assert clips["side"]["right"] > 1.5*clips["side"]["left"], clips["side"]
    assert clips["boxed"]["right"] > clips["boxed"]["left"] and clips["open"]["left"] > clips["open"]["right"], clips
    return dict(build=build, eye=eye, clips={k: round(v["both"]/clips["open"]["both"], 4) for k, v in clips.items()},
                hum=voice["obstruction"], starts=stream["state"]["starts"], late=stream["late"])


if __name__ == "__main__":
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    with fixture("desktop-player") as (p, browser):
        p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
        rev = author(p)
        folder, binary, receipt = exported(p, rev)
        report = dict(build=p.build, target=receipt["target"], files=receipt["files"], route=routes(p, rev, binary))
        report["icons"] = icons(p)
        if browser:
            report["browser"] = browser_route(p, report["route"]["route"])
        else:
            print("SKIPPED the route in Chromium, pass --client target/client --browser", file=sys.stderr)
        if os.environ.get("DESKTOP_WINDOW", "1") != "0":
            report["window"] = windowed(p, folder, binary)
            assert report["window"]["inputs"] >= 2, report["window"]
            assert report["window"]["peak"] > 300, "the mix is silent"
        else:
            print("SKIPPED everything in a window, DESKTOP_WINDOW is 0", file=sys.stderr)
        report["example"] = example(p, os.environ.get("DESKTOP_WINDOW", "1") != "0")
        if os.environ.get("DESKTOP_WINDOW", "1") != "0":
            report["spatial"] = spatial(p, rev)
            report["streamed"] = streamed(p)
            report["occluded"] = occluded(p)
            report["edited"] = edited(p)
        if "DESKTOP_PROOF" in os.environ:
            Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2)+"\n")
        print(json.dumps(report))
