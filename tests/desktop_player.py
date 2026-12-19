"""Desktop player checks: export.native, digest parity with the headless runner, and a windowed run.

Needs a player built by scripts/native.sh. DESKTOP_PLAYER names another one.
DESKTOP_WINDOW=0 skips the part that opens a window. With --browser the
same route also runs in Chromium. DESKTOP_PROOF names a file for the report.
"""
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import wave
from engine_fixture import ROOT, fixture

PLAYER = Path(os.environ.get("DESKTOP_PLAYER") or
              ROOT/"target/native"/("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player"))
AUDIO = dict(
    cues={"bed": {"file": "source", "bus": "music"}},
    graphs={"blip": dict(duration=.2, nodes=[dict(id="tone", type="oscillator", hz=440)])})
# Every recorded command moves authoritative state, so a digest proves that
# the window delivered the same inputs at the same ticks.
CONTROLS = dict(move=True, actions=[dict(id="fire", label="Fire", mouse=0)])
SCRIPT = """return {step(f){
    const old=f.state||{}
    let presses=old.presses||0, last=old.last||0
    if(f.pressed.fire){ presses+=1; last=f.tick; f.sound("blip") }
    if(f.tick===2) f.sound("bed")
    return {state:{presses,last,travel:(old.travel||0)+(f.input.moveX||0)}}
}}"""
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
    return p.mcp("scene.patch", base=rev, ops=ops, requestKey="author")["revision"]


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
    assert binary.read_bytes() == PLAYER.read_bytes()
    assert (folder/"THIRD-PARTY-NOTICES.txt").read_text().startswith("PsychoEngine desktop player")
    manifest = json.loads((folder/"content/manifest.json").read_text())
    assert manifest["kind"] == "local-native" and manifest["build"] == p.build == web["build"]
    names = set(manifest["files"])
    assert {"world.json", "orders.psbc", "interface.pui"} <= names, sorted(names)
    assert not [n for n in names if n.endswith(BROWSER_ONLY)], sorted(names)
    assert names == {n for n in web["files"] if not n.endswith(BROWSER_ONLY)}
    for name, item in manifest["files"].items():
        assert item["sha256"] == web["files"][name]["sha256"], name
    on_disk = {str(f.relative_to(folder/"content")).replace(os.sep, "/").removesuffix(".br")
               for f in (folder/"content").rglob("*") if f.is_file()}
    assert on_disk == names | {"manifest.json"}, on_disk ^ names
    p.call("export.native", build=p.build, path="outside", requestKey="outside", reject="dist")
    return folder, binary, out


def routes(p, rev, binary):
    """One route through the engine's runner, the desktop player and, when asked, a browser."""
    levels = [(3, {"fire": 1}), (4, {}), (40, {"moveX": 1}), (41, {"moveX": 1, "fire": 1}),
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
        {"wait": {"tick": 120}},
        {"record": "played.json", "inspect": "play.json"},
        {"capture": "play.png"},
        {"tap": "Escape"},
        {"wait": {"phase": "paused"}}, {"wait": {"node": "save"}},
        {"record": "at-save.json"},
        {"press": "save"}, {"wait": {"frames": 10}},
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
    assert read("paused.json")["persistence"] == dict(mode="persistent", slot="local", tick=saved["tick"], generation=1)
    assert restored["recording"]["inputs"] == saved["recording"]["inputs"] and restored["tick"] > saved["tick"]
    resumed = dict(seat=0, seed=restored["recording"]["seed"], recording=restored["recording"],
                   expect={"digest": restored["digest"]})
    assert p.call("route.play", build=p.build, route=resumed, requestKey="resumed")["verdict"] == "pass"
    menu, play, paused, played = read("menu.json"), read("play.json"), read("paused.json"), read("played.json")
    assert menu["phase"] == "menu" and menu["ui"]["backend"] == "wgpu" and not menu["errors"], menu["errors"]
    assert play["phase"] == "playing" and paused["phase"] == "paused" and not paused["errors"], paused["errors"]
    assert (work/"menu.png").stat().st_size > 2000 and (work/"play.png").stat().st_size > 2000
    assert played["tick"] >= 120 and played["digest"] == played["recording"]["digest"]
    inputs = [c["input"] for c in played["recording"]["inputs"]]
    # Space, the first controller button and a left click each fire once. D
    # and the left stick move in opposite directions.
    assert sum(1 for i in inputs if i.get("fire") == 1) == 3, inputs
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


if __name__ == "__main__":
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    with fixture("desktop-player") as (p, browser):
        p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
        rev = author(p)
        folder, binary, receipt = exported(p, rev)
        report = dict(build=p.build, target=receipt["target"], files=receipt["files"], route=routes(p, rev, binary))
        if browser:
            report["browser"] = browser_route(p, report["route"]["route"])
        if os.environ.get("DESKTOP_WINDOW", "1") != "0":
            report["window"] = windowed(p, folder, binary)
            assert report["window"]["inputs"] >= 2, report["window"]
            assert report["window"]["peak"] > 300, "the mix is silent"
        if "DESKTOP_PROOF" in os.environ:
            Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2)+"\n")
        print(json.dumps(report))
