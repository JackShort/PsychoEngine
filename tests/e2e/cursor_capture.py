"""ER-197. Losing temporary camera capture must not pause an opted-in game."""
from argparse import ArgumentParser
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from author import Client, await_build, workplace


MENU = """
function view(u) {
  if (u.game.phase === "playing") return <screen id="look">
    <panel id="cancel" onPointerDown="cancel" onPointerUp="end" onDrag="turn" onWheel="wheel">
      <text id="wheel-value" role="status">{"Wheel " + (u.state.wheel || 0)}</text>
    </panel>
    <panel id="normal" onPointerDown="normal" onPointerUp="end" onDrag="turn"/>
    <panel id="always" onPointerDown="always"/>
  </screen>
  if (u.game.phase === "paused") return <screen>
    <button autofocus id="resume" onPress="resume">Resume</button>
  </screen>
  return <screen><button autofocus id="start" onPress="start">Start</button></screen>
}
function handle(e, s, u) {
  if (e.action === "wheel") s.wheel = e.detail.delta
  if (e.action === "start") command("start")
  if (e.action === "resume") command("resume")
  if (e.action === "back") {
    if (u.game.phase === "playing") command("pause")
    if (u.game.phase === "paused") command("resume")
  }
  if (e.action === "cancel" && e.detail.button === 2)
    command("cursor", {mode:"captured", untilRelease:2, onLoss:"cancelDrag"})
  if (e.action === "normal" && e.detail.button === 2)
    command("cursor", {mode:"captured", untilRelease:2})
  if (e.action === "always" && e.detail.button === 2)
    command("cursor", {mode:"captured"})
}
"""
STYLE = """
screen { width: 100%; height: 100%; }
button { width: 240px; height: 110px; font-size: 32px; background: #162433; color: #ffffff; }
#look { flex-direction: row; }
#cancel { width: 33%; height: 100%; background: #163c38; }
#normal { width: 34%; height: 100%; background: #353c44; }
#always { width: 33%; height: 100%; background: #57341e; }
"""


def project(client, work):
    path = work / "game"
    client("project.create", path=str(path), template="blank", requestKey="cursor")
    opened = client("session.open", project=str(path), requestKey="session")
    client.session = opened["session"]
    controls = dict(move=True, look=True, cursor="visible",
                    actions=[dict(id="fast", key="ShiftLeft"), dict(id="slow", key="ShiftRight")])
    play = dict(state={}, controls=controls)
    ops = [dict(op="game.set", field="play", value=play)]
    changed = client("scene.patch", base=opened["revision"], ops=ops, requestKey="controls")["revision"]
    source = dict(version=1, jsx=MENU, css=STYLE, initial={}, hotKeys={"Escape": "back"})
    revision = client("ui.set", base=changed, source=source, requestKey="menu")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    client("export.web", build=job["build"], path="dist/web", requestKey="web")
    return path / "dist/web"


def main():
    parser = ArgumentParser()
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release"/("engine.exe" if os.name=="nt" else "engine"))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "cursor-capture") as work:
        client = Client(args.engine.resolve(), work / "sessions")
        client.env["ENGINE_RESIDENT"] = "0"
        content = project(client, work)
        subprocess.run(["node", Path(__file__).with_name("cursor-capture.mjs"), content], check=True, timeout=240)


if __name__ == "__main__":
    main()
