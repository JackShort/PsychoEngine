"""Repeated glyphs must survive a complete change of level and renderer (ER-187)."""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from author import Client, await_build, workplace
from output_switch import png

LEVELS = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let frame = std.json.Cursor.new(input)
    let tick = frame.i64_or("tick", 0i64) catch { _ => 0i64 }
    if tick == 10i64 { return .Ok("{\"level\":{\"to\":\"vault\"}}") }
    .Ok("{}")
}
"""
MENU = """
function view(u) {
  if (u.game.phase === "playing") {
    return <screen><button id="pause" onPress="pause">Pause</button></screen>
  }
  if (u.game.phase === "paused") {
    return <screen><button id="resume" onPress="resume">Resume</button></screen>
  }
  return <screen><button id="start" onPress="start">Resume</button></screen>
}
function handle(e, s, u) {
  if (e.action === "start") command("start")
  if (e.action === "pause") command("pause")
  if (e.action === "resume") command("resume")
}
"""
STYLE = """
screen { width: 100%; height: 100%; padding: 24px; }
button { width: 280px; height: 84px; font-size: 42px; background: #090a0b; color: #ffffff; }
"""


def project(client, work):
    path = work / "game"
    client("project.create", path=str(path), template="blank", requestKey="lettering")
    opened = client("session.open", project=str(path), requestKey="session")
    client.session = opened["session"]
    vault = dict(tags=["vault"], terrain=dict(form="flat", water="dry", turf="#315B6D"),
                 environment=dict(vegetation=0, fog=.12, sun=[.3, .8, -.5]))
    levels = dict(version=1, initial="shore", shared=["camera"], leadTicks=2, references=[],
                  scenes=dict(shore={}, vault=vault))
    play = dict(state={}, controls=dict(move=False, look=False), levels=levels)
    actor = dict(Transform=dict(translation=[0, 2, 0]), Visual=dict(kind="sphere", size=[2, 2, 2], color="#138AD0"))
    ops = [dict(op="create", id="gate", tags=["vault"], components=actor),
           dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=LEVELS)]
    changed = client("scene.patch", base=opened["revision"], ops=ops, requestKey="place")["revision"]
    revision = client("ui.set", base=changed, source=dict(version=1, jsx=MENU, css=STYLE, initial={}),
                      requestKey="menu")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    client("export.web", build=job["build"], path="dist/web", requestKey="web")
    return path


def verify(folder):
    masks = []
    for name, phase, key in (("menu", "menu", "start"), ("paused", "paused", "resume"),
                             ("again", "paused", "resume")):
        report = json.loads((folder/f"{name}.json").read_text())
        assert report["phase"] == phase and not report.get("errors"), report.get("errors")
        if phase == "paused":
            assert report["tick"] >= 10 and report["hud"]["play"]["level"]["id"] == "vault", report["hud"]
        button = next(node for node in report["ui"]["semantics"] if node["id"] == key)
        assert button["name"] == "Resume" and button["interactive"], button
        width, height, channels, image = png(folder/f"{name}.png")
        rect = button["bounds"]
        # Ignore focus rings, scenery and the system pointer. All six glyphs
        # use the same size, style, background and logical button rectangle.
        sx, sy = width / 640, height / 400
        left = round((rect["x"] + 6) * sx)
        top = round((rect["y"] + 6) * sy)
        right = round((rect["x"] + rect["width"] - 6) * sx)
        bottom = round((rect["y"] + rect["height"] - 6) * sy)
        masks.append({(x - left, y - top) for y in range(top, bottom) for x in range(left, right)
                      if min(image[y][x*channels:x*channels+3]) > 170})
    reference = masks[0]
    assert len(reference) > 250, f"no control glyphs in {folder} ({len(reference)} bright pixels)"
    for mask in masks[1:]:
        matched = len(mask & reference)
        print(folder.name, "repeated white glyph pixels", matched, "of", len(reference), "ink", len(mask), flush=True)
        assert matched >= len(reference)*.97 and matched >= len(mask)*.97, (folder, matched, len(reference), len(mask))


def native(player, content, folder):
    steps = [
        {"wait": {"node": "start", "phase": "menu"}}, {"wait": {"frames": 6}},
        {"inspect": "menu.json", "capture": "menu.png"}, {"press": "start"},
        {"wait": {"phase": "playing", "node": "pause", "tick": 30}, "within": 1200},
        {"press": "pause"}, {"wait": {"node": "resume", "phase": "paused"}}, {"wait": {"frames": 6}},
        {"inspect": "paused.json", "capture": "paused.png"}, {"press": "resume"},
        {"wait": {"phase": "playing", "node": "pause", "frames": 6}},
        {"press": "pause"}, {"wait": {"node": "resume", "phase": "paused"}}, {"wait": {"frames": 6}},
        {"inspect": "again.json", "capture": "again.png"}, {"exit": True},
    ]
    script = folder / "script.json"
    script.write_text(json.dumps(steps))
    proc = subprocess.run([player.resolve(), content, "--size", "640x400", "--data", folder/"data",
                           "--audio", "null", "--script", script],
                          cwd=folder, capture_output=True, text=True, timeout=240)
    assert not proc.returncode, (proc.returncode, proc.stderr[-1200:], proc.stdout[-400:])


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release"/("engine.exe" if os.name=="nt" else "engine"))
    parser.add_argument("--player", type=Path, default=Path(os.getenv("DESKTOP_PLAYER", ROOT/"target/native"/
                                                           ("psychoengine-player.exe" if os.name=="nt" else "psychoengine-player"))))
    parser.add_argument("--backend", choices=("both", "browser", "native"), default="both")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "lettering-") as work:
        client = Client(args.engine.resolve(), work / "state")
        client.env["ENGINE_RESIDENT"] = "0"
        content = project(client, work) / "dist/web"
        if args.backend != "native":
            browser = work / "browser"
            browser.mkdir()
            subprocess.run(["node", Path(__file__).with_name("ui-renderer-swap.mjs"), content, browser],
                           check=True, timeout=200)
            verify(browser)
        if args.backend != "browser":
            desktop = work / "native"
            desktop.mkdir()
            native(args.player, content, desktop)
            verify(desktop)


if __name__ == "__main__":
    main()
