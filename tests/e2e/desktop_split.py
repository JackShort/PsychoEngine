"""Two local players in the desktop player.

Authors tests/fixtures/split.venom with scripts/author.py, exports it with
export.native and plays it in a window. The keyboard is player one and a
scripted controller joins as player two. Checks the two views, seats, the P2
action names, rumble reaching the right seat, and a seat kept across an unplug.

Needs target/release/engine and a player built by scripts/native.sh.
DESKTOP_PLAYER names another player. --out keeps the work folder.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
PLAYER = Path(os.environ.get("DESKTOP_PLAYER") or
              ROOT/"target/native"/("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player"))


def pad(**state):
    buttons = [0]*16
    buttons[0] = state.pop("fire", 0)
    return dict(index=1, id="virtual B", rumble=True, buttons=buttons, axes=[state.pop("x", 0), 0, 0, 0], **state)


SCRIPT = [
    {"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"key": "Enter", "down": True}, {"key": "Enter", "down": False},
    {"wait": {"phase": "playing"}}, {"wait": {"frames": 20}}, {"capture": "split.png"}, {"inspect": "start.json"},
    # A controller joins on its first press after it rests. Plugging in alone does not join.
    {"pads": [pad()]}, {"wait": {"frames": 5}}, {"inspect": "listed.json"},
    {"pads": [pad(fire=1)]}, {"wait": {"frames": 5}}, {"inspect": "joined.json"},
    {"pads": [pad()]}, {"wait": {"frames": 5}},
    # Player two's stick reaches the game under the P2 names only.
    {"pads": [pad(x=1)]}, {"wait": {"frames": 5}}, {"inspect": "stick.json"},
    {"pads": [pad()]}, {"wait": {"frames": 5}},
    {"pads": [pad(fire=1)]}, {"wait": {"frames": 10}}, {"pads": [pad()]}, {"wait": {"frames": 10}}, {"inspect": "hit.json"},
    # The keyboard stays player one, with plain action names.
    {"key": "Space", "down": True}, {"wait": {"frames": 5}}, {"key": "Space", "down": False}, {"wait": {"frames": 10}},
    {"inspect": "one.json"},
    # A cutscene that both have to skip. A tap of the keyboard is one vote, and it stays.
    {"pads": [pad(fire=1)]}, {"wait": {"frames": 10}}, {"pads": [pad()]}, {"wait": {"frames": 10}},
    {"key": "Space", "down": True}, {"wait": {"frames": 5}}, {"key": "Space", "down": False}, {"wait": {"frames": 20}},
    {"inspect": "vote.json"},
    {"pads": [pad(fire=1)]}, {"wait": {"frames": 10}}, {"pads": [pad()]}, {"wait": {"frames": 10}}, {"inspect": "skipped.json"},
    # Unplugging pauses and reserves seat two for the same controller, which resumes it without a press.
    {"pads": []}, {"wait": {"frames": 5}}, {"inspect": "gone.json"},
    {"pads": [pad()]}, {"wait": {"frames": 5}}, {"inspect": "back.json"},
    {"exit": True},
]


def thumps(s):
    return [v["value"] for v in s["hud"]["play"].get("stats") or []]


def main():
    flags = argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    flags.add_argument("--out", type=Path)
    args = flags.parse_args()
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    if args.out:
        return check(args, args.out.resolve())
    # A run writes over 100 MB. Those of a failed one stay to be looked at.
    work = Path(tempfile.mkdtemp(prefix="desktop-split-")).resolve()
    check(args, work)
    shutil.rmtree(work, ignore_errors=True)


def check(args, work):
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    env = dict(os.environ, ENGINE_NATIVE_PLAYER=str(PLAYER))
    subprocess.run([sys.executable, "-B", str(ROOT/"scripts/author.py"), str(ROOT/"tests/fixtures/split.venom"),
                    "--engine", str(args.engine), "--out", str(work/"author")], check=True, env=env, cwd=ROOT, timeout=900)
    report = json.loads((work/"author/author.json").read_text())
    call = dict(build=report["build"], path="dist/desktop", requestKey="native")
    if report.get("session"):
        call["session"] = report["session"]
    proc = subprocess.run([str(args.engine), "export.native", json.dumps(call)], capture_output=True, text=True,
                          env=dict(env, ENGINE_STATE=str(work/"author/state")), cwd=ROOT, timeout=300)
    assert not proc.returncode, proc.stderr[-3000:] + proc.stdout[-3000:]
    out = json.loads(proc.stdout)
    out = out.get("result", out)
    play = work/"play"
    play.mkdir()
    (play/"script.json").write_text(json.dumps(SCRIPT))
    proc = subprocess.run([out["executable"], "--size", "960x540", "--data", str(play/"data"), "--script", str(play/"script.json")],
                          capture_output=True, text=True, timeout=300, cwd=play)
    assert not proc.returncode, proc.stderr[-4000:]
    read = lambda name: json.loads((play/name).read_text())

    start = read("start.json")
    views = start["metrics"]["presented"]["views"]
    assert len(views) == 2, start["metrics"]["presented"]
    [x0, y0, w0, h0], [x1, y1, w1, h1] = views
    assert [x0, y0, y1, x1, h1] == [0, 0, 0, w0, h0], views
    assert abs(w0-w1) <= 1 and w0 > h0/2, "two halves of a landscape display: %s" % views
    assert start["input"]["pads"]["seats"] == 2, start["input"]["pads"]
    assert start["cameraArm"] is None

    listed = read("listed.json")["input"]["pads"]
    assert [p["seat"] for p in listed["pads"]] == [None], listed
    joined = read("joined.json")
    assert joined["input"]["pads"]["pads"][0]["seat"] == 1, joined["input"]["pads"]
    assert [c["kind"] for c in joined["input"]["pads"]["changes"]] == ["connect", "join"]
    assert thumps(joined)[1] == 0, "the joining press is not input"

    levels = read("stick.json")["input"]["levels"]
    assert levels.get("moveXP2") == 1 and "moveX" not in levels, levels

    hit = read("hit.json")
    assert thumps(hit) == [0, 1], thumps(hit)
    haptics = hit["input"]["haptics"]
    # The rumble cue names seat 1, which only the controller holds.
    assert haptics["last"]["seat"] == 1 and haptics["last"]["reached"] == 1, haptics
    assert hit["input"]["pads"]["played"] == 1, hit["input"]["pads"]

    one = read("one.json")
    assert thumps(one) == [1, 1], thumps(one)
    last = one["input"]["haptics"]["last"]
    assert last["seat"] == 0 and last["reached"] == 0, "no controller holds seat one"
    assert one["input"]["pads"]["played"] == 1
    assert one["input"]["haptics"]["invalid"] == 0

    vote, skipped = read("vote.json"), read("skipped.json")
    assert vote["hud"]["play"]["message"] == "1 of 2 want to skip", vote["hud"]["play"]
    assert len(vote["metrics"]["presented"].get("views") or []) < 2, "the cutscene has the whole display"
    assert skipped["hud"]["play"]["message"] == "" and thumps(skipped)[0] == 1, "the vote of player one is no thump: %s" % skipped["hud"]["play"]
    assert len(skipped["metrics"]["presented"]["views"]) == 2, skipped["metrics"]["presented"]

    gone = read("gone.json")
    assert gone["input"]["pads"]["pads"] == [] and gone["input"]["pads"]["reserved"] == {"1": "virtual B"}, gone["input"]["pads"]
    assert gone["phase"] == "paused"
    back = read("back.json")["input"]["pads"]
    assert back["pads"][0]["seat"] == 1 and back["changes"][-1]["kind"] == "rejoin", back

    result = dict(build=report["build"], views=views, played=one["input"]["pads"]["played"],
                  haptics=one["input"]["haptics"], **(dict(capture=str(play/"split.png")) if args.out else {}))
    print(json.dumps(result))


if __name__ == "__main__":
    main()
