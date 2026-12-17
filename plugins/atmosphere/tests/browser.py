"""Author and verify the two standalone weather studies through public tools."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from harbor import scene

TESTS = Path(__file__).resolve().parent
ROOT = TESTS.parent
PRESETS = ROOT / "presets"
SDK = Path(os.environ["ENGINE_HOME"])
sys.path.insert(0, str(ROOT.parents[1] / "tools"))
from guestbuild import Project, write

TICKS = [2, 112, 302, 415, 492, 540, 600, 602, 612, 690, 806, 902, 1202, 1203, 1207]


def read(path):
    return json.loads(path.read_text())


def digest(file):
    return sha256(file.read_bytes()).hexdigest()


def game(data, installed):
    source = (ROOT / "examples/weather.game.psy").read_text()
    inspect = (TESTS / "storm.game.psy").read_text()
    if installed:
        inspect += (TESTS / "forcing.psy").read_text()
    return "\n".join([
        "const weatherData=" + json.dumps(data, separators=(",", ":")),
        "const installed=" + json.dumps(installed),
        (PRESETS / "library.psy").read_text(),
        source.replace("// @inspect", inspect)
    ])


def stage(p, data):
    script = game(data, False)
    place = data["name"]
    ops = scene(script, place, audio=read(PRESETS / "thunder.json"))
    rev = p.base
    for i in range(0, len(ops), 10):
        rev = p.call("scene.patch", base=rev, ops=ops[i:i + 10],
                     requestKey="set/" + str(i))["revision"]
    return rev


def install(p, rev):
    manifest = read(ROOT / "plugin.json")
    allow = {"atmosphere": manifest["permissions"]}
    return p.call("plugin.package.install", base=rev, path=str(ROOT), allow=allow,
                  requestKey="attach")["revision"]


def source(p, rev, data, active):
    return p.call("scene.patch", base=rev, requestKey="select/" + str(active),
                  ops=[dict(op="script.set", id="game", source=game(data, active))])["revision"]


def observe(p, rev, tag, ticks, buttons=()):
    run = p.call("run.start", revision=rev, seat=0, requestKey="run/" + tag)["run"]
    for tick, name in buttons:
        for dt, input_values in [(0, {name: 1}), (1, {})]:
            uid = "flight" + str(tick + dt)
            cmd = dict(action="input", tick=tick + dt, id=uid, input=input_values)
            p.call("run.input", expectedTick=0, run=run, command=cmd, requestKey=tag + "/" + uid)
    rows, prev = [], 0
    for tick in ticks:
        start = time.monotonic()
        step = p.call("run.step", run=run, expectedTick=prev, ticks=tick - prev,
                      requestKey="step/" + tag + "/" + str(tick))
        if step["tick"] != tick:
            raise RuntimeError(str(step.get("failure", step))[:800])
        state = p.call("play.inspect", run=run)["state"]
        if state["storm"]["rejected"]:
            raise AssertionError(state["storm"]["lastError"])
        rows.append(dict(tick=tick, digest=step["digest"], state=state))
        print(tag, tick, "rain", state["reading"]["rain"], "snow", state["reading"]["snow"],
              "step ms", round(1000 * (time.monotonic() - start)), flush=True)
        prev = tick
    return run, rows



def check(receipt):
    states = {row["tick"]: row["state"] for row in receipt["observations"]}
    if 1203 not in states:
        return
    if receipt["tag"] != "active":
        assert all(not s["active"] and s["storm"]["rejected"] == 0 for s in states.values())
        return
    for tick, s in states.items():
        limited = receipt["layers"] == 2 and s["provider"]["regions"] == 1
        cells = 210 if limited else 245
        assert s["active"] and s["provider"]["cells"] == cells
        assert s["provider"]["requested"] == [7, 5, 7]
        assert s["provider"]["resolution"] == ([6, 5, 7] if limited else [7, 5, 7])
        assert s["provider"]["tick"] == s["reading"]["tick"] == tick - 1
        assert s["shelter"]["sheltered"] and not s["shelter"]["snow"] and not s["shelter"]["rain"]
        assert not s["shelter"]["snowCover"] and not s["shelter"]["wetness"]
        assert not s["storm"]["rejected"] and s["budget"]["limited"] == limited
        assert s["budget"]["stormBytes"] == 4096
        expected=256*(s["provider"]["regions"]+1) if s["provider"]["effects"]&18 else 0
        assert s["budget"]["travelBytes"] == expected
        assert s["budget"]["climateBytes"] == 48 + cells * 32
        for key in ("rain", "snow", "wind", "density", "direct", "extinction", "ambient", "clouds"):
            assert abs(s["core"][key] - s["field"][key]) < .0001, (tick, key, s["core"], s["field"])
    if receipt["name"] == "harbour":
        for t, value in [(2, 0), (602, .9), (1202, 0), (1203, 0)]:
            assert abs(states[t]["reading"]["rain"] - value) < .0001, t
        assert states[1202]["provider"]["regions"] == 1 and not states[1203]["provider"]["regions"]
        assert states[2]["storm"]["wetness"] == 0
        assert states[806]["storm"]["wetness"] > states[1203]["storm"]["wetness"] > .25
    else:
        assert [states[t]["reading"]["mean"][0] for t in (2, 602, 902)] == [8, 0, -8]
        assert abs(states[602]["reading"]["snow"] - .88) < .0001
        assert states[2]["storm"]["snowCover"] < .01 and states[1203]["storm"]["snowCover"] == 1
    storm = states[1203]["storm"]
    strike, voice = states[602]["strike"], receipt["mix"]["voices"][0]
    assert strike["tick"] == 601 and storm["thunder"]["played"] == 1
    assert not receipt["mix"]["dropped"] and not receipt["mix"]["clipped"]
    assert voice["cue"] == "thunder" and voice["start"] == strike["thunderTick"] * 800
    assert storm["thunder"]["lastId"] == strike["soundId"]
    assert abs(receipt["mix"]["firstSignal"] - voice["start"]) <= 5
    assert receipt["flight"]["rows"][-1]["state"]["provider"]["flashGain"] < .1


def export(p, folder, tag, rev, data, quick):
    ticks = [2, 12] if quick else TICKS
    run, rows = observe(p, rev, tag, ticks)
    dist = p.export(rev, tag)
    verification = json.loads(subprocess.check_output([p.binary, "verify", dist], env=p.env))
    assert verification["build"] == p.build
    receipt = dict(name=data["name"], layers=data["configure"]["layers"], tag=tag, build=p.build,
                   revision=rev, root=str(dist), verified=verification, run=run, session=p.session,
                   providers=p.call("plugin.inspect")["providers"], observations=rows)
    if not quick:
        receipt["recording"] = p.call("run.recording", run=run)["recording"]
        receipt["mix"] = p.call("audio.render", run=run, requestKey="sound/" + tag)["report"]
        assert receipt["mix"]["scheduled"] == int(tag == "active")
        if tag != "restored":
            flight = [(15, "below"), (112, "climb"), (299, "entry"), (436, "inside"),
                      (512, "crossing"), (602, "muted"), (690, "exit"), (712, "road"), (730, "cover")]
            buttons = [(3, "fly"), (82, "shade"), (705, "camera"), (721, "camera")]
            take, rows = observe(p, rev, tag + "Flight", [tick for tick, _ in flight], buttons)
            assert rows[-1]["state"]["view"] == 2 and rows[-1]["state"]["dimmed"]
            receipt["flight"] = dict(buttons=buttons, labels=[k for _, k in flight], rows=rows,
                                     recording=p.call("run.recording", run=take)["recording"])
    receipt["inputs"] = {"pin": os.environ.get("PIN"),
        "wasm": digest(ROOT / "lib/atmosphere.wasm"), "manifest": digest(ROOT / "plugin.json"),
        "location": digest(ROOT / "examples/locations.py"), "game": digest(ROOT / "examples/weather.game.psy"),
        "preset": sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()}
    write(folder / (tag + ".json"), receipt)
    check(receipt)
    print("exported", tag, p.build, flush=True)
    return receipt


def author(folder, args):
    folder.mkdir(parents=True, exist_ok=False)
    p = Project(folder)
    data = read(PRESETS / (args.place + ".json"))
    data["configure"]["layers"] = args.layers
    rev = stage(p, data)
    if not args.active_only:
        base = export(p, folder, "baseline", rev, data, args.quick)
        assert not base["providers"]
    if args.base_only:
        return
    rev = source(p, install(p, rev), data, True)
    supplied = export(p, folder, "active", rev, data, args.quick)
    assert supplied["providers"]["atmosphere.field"]["owner"] == "atmosphere"
    if not args.active_only:
        rev = source(p, rev, data, False)
        rev = p.call("plugin.package.remove", base=rev, id="atmosphere", requestKey="remove")["revision"]
        restored = export(p, folder, "restored", rev, data, args.quick)
        assert not restored["providers"]
        assert restored["observations"] == base["observations"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--place", choices=["harbour", "mountain"], default="harbour")
    parser.add_argument("--layers", type=int, choices=[1, 2], default=1)
    parser.add_argument("--quick", action="store_true")
    parser.add_argument("--native-only", action="store_true")
    parser.add_argument("--reuse", action="store_true")
    which = parser.add_mutually_exclusive_group()
    which.add_argument("--active-only", action="store_true")
    which.add_argument("--base-only", action="store_true")
    options = parser.parse_args()
    target = options.folder.resolve()
    if not options.reuse:
        author(target, options)
    if not options.native_only:
        subprocess.run(["node", TESTS / "browser.mjs", target], check=True, cwd=target)
