"""Build and exercise a statically linked Venom game and menu.

    scripts/with-env python3 -B tests/e2e/linked_menu.py --engine target/release/engine

The default constructs both players in an isolated source copy. --players
accepts an existing paired build using PE_LINK_GAME=tests/fixtures/linked-menu/binding.json.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import link_game
from author import Client, await_build, workplace

FIXTURE = ROOT / "tests/fixtures/linked-menu/binding.json"
STYLE = """
screen { width: 100%; height: 100%; flex-direction: column; padding: 4px; gap: 4px; }
button, panel { width: 180px; height: 36px; background: #427b97; }
text { width: 240px; height: 28px; }
"""


def make_players(destination, fixture=FIXTURE):
    destination.mkdir()
    for name in ("packages", "plugins", "scripts", "tools", "web", "assets",
                 "targets", "kits", "licenses", "pkg", "ffi"):
        shutil.copytree(ROOT / name, destination / name, symlinks=True,
                        ignore=shutil.ignore_patterns("target", ".git", "__pycache__", ".cache"))
    for name in ("workspace.blood", "package.json", "LICENSE", "THIRD-PARTY-NOTICES.txt"):
        shutil.copy(ROOT / name, destination / name)
    env = {**os.environ, "PE_LINK_GAME": str(Path(fixture).resolve()),
           "PE_WASM_DB": str(destination.resolve() / "target/link-wasm-db"),
           "VENOM_DB": str(destination.resolve() / "target/link-native-db")}
    subprocess.run(["scripts/wasm.sh", "web"], cwd=destination, env=env, check=True)
    subprocess.run(["scripts/with-env", sys.executable, "-B", "scripts/native_player.py", "--game-only"],
                   cwd=destination, env=env, check=True)
    return destination


def build_project(client, work, link):
    project = work / "project"
    client("project.create", path=str(project), id=link.game, template="blank", requestKey="pilot")
    game_file = project / "game.json"
    game = json.loads(game_file.read_text())
    game.update(name="Pilot", rules=link.rules)
    game_file.write_text(json.dumps(game))
    (project / "scripts" / (link.rules + ".venom")).write_text(link.script())
    ui = project / "ui"
    (ui / "config.json").write_text(json.dumps(
        dict(version=1, entry="venom:" + link.menu, initial={"actions": 0})))
    (ui / "game.css").write_text(STYLE)
    (ui / "game.jsx").unlink(missing_ok=True)
    assert not any(p.suffix in (".js", ".mjs", ".jsx") for p in ui.rglob("*"))
    opened = client("session.open", project=str(project), branch="main", requestKey="session")
    client.session = opened["session"]
    job = await_build(client, client("build.create", revision=opened["revision"], requestKey="build"))
    assert job["state"] == "succeeded", str(job)[:1200]
    build = job.get("result",job)["build"]
    client("build.verify", build=build)
    client("export.web", build=build, path="dist/web", requestKey="web")
    native = client("export.native", build=build, path="dist/desktop", requestKey="desktop")
    assert not native.get("gameLibrary"), native
    app = project / "dist/web" / ("app-" + build)
    assert not (app / "scripts/game.wasm").exists()
    assert link.script().strip() in (app / "orders.venom").read_text()
    assert (app / "interface.pui").is_file()
    return app, Path(native["executable"])


def make_client(binary, players, work):
    client = Client(binary.resolve(), work / "state")
    for key in ("ENGINE_SESSION", "ENGINE_SOCKET", "PE_LINK_GAME"):
        client.env.pop(key, None)
    native = players / "target/native/psychoengine-player"
    if os.name == "nt":
        native = native.with_suffix(".exe")
    client.env.update(ENGINE_HOME=str(players), ENGINE_NATIVE_PLAYER=str(native),
                      ENGINE_RESIDENT="0", VENOM_BIN=str(work / "compiler-unavailable"))
    return client


def standalone(game, work):
    missing = work / "no-development-tools"
    env = dict(HOME=str(work), USERPROFILE=str(work), ENGINE_HOME=str(missing),
               PATH=str(missing), VENOM_BIN=str(missing/"venom"), BLOOD_STD_STORE=str(missing))
    for name in ("SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"):
        if name in os.environ:
            env[name] = os.environ[name]

    def run(*args):
        p = subprocess.run([game, *args, "--data", work / "userdata"], cwd=work, env=env,
                           timeout=180, capture_output=True, text=True)
        assert p.returncode == 0, (p.returncode, p.stderr[-2200:], p.stdout[-600:])

    def read(name):
        return json.loads((work / name).read_text())

    # A recording from the standalone browser module must be playable
    # by the executable, including the intermediate seek checkpoints.
    run("--route", work/"route.json", "--report", work/"report.json")
    result = read("report.json")
    assert result["restored"] and result["verdict"] == "pass", result
    assert result["digest"] == read("browser.json")["digest"], result
    assert len(result["checkpoints"]) == 3 and all(c["match"] for c in result["checkpoints"])

    steps = [
        {"wait": {"node": "start"}}, {"inspect": "menu.json"},
        {"tap": "Enter"}, {"wait": {"phase": "playing", "tick": 8}, "within": 600},
        {"press": "prefs"}, {"wait": {"frames": 5}}, {"inspect": "prefs.json"},
        {"focus": False}, {"wait": {"frames": 2}}, {"focus": True},
        # The logical flight panel spans x=4..184, y=84..120 regardless of display density.
        {"pointer": "pointerdown", "button": 2, "x": 80, "y": 102},
        {"pointer": "pointerup", "button": 2, "x": 80, "y": 102},
        {"wait": {"frames": 10}}, {"inspect": "turn.json", "record": "native.json"},
        {"press": "pause"}, {"wait": {"phase": "paused", "node": "save"}},
        {"press": "save"}, {"wait": {"node": "load"}, "within": 600},
        {"inspect": "saved.json"}, {"press": "resume"}, {"wait": {"phase": "playing", "node": "turn"}},
        {"press": "turn"}, {"wait": {"frames": 10}}, {"inspect": "again.json"},
        {"press": "pause"}, {"wait": {"node": "load"}}, {"press": "load"},
        {"wait": {"phase": "playing", "node": "turn"}, "within": 600},
        {"wait": {"frames": 4}}, {"inspect": "restored.json"},
        {"press": "turn"}, {"wait": {"frames": 10}}, {"inspect": "continued.json"}, {"exit": True},
    ]
    (work / "script.json").write_text(json.dumps(steps))
    run("--size", "640x400", "--audio", "null", "--script", work / "script.json")
    prefs = read("prefs.json")
    assert any(n["id"] == "prefs" and n["name"] == "Captions on" for n in prefs["ui"]["semantics"])
    for name, turns in (("turn", 1), ("again", 2), ("restored", 1), ("continued", 2)):
        frame = read(name + ".json")
        assert not frame["errors"], frame["errors"]
        assert frame["hud"]["play"]["camera"]["eye"][0] == turns, frame["hud"]
    print("Linked desktop preferences, pause, save, restore, handlers and recording passed")


def verify(app, game, work):
    menu = ROOT / "tests/e2e/linked-menu.mjs"
    worker = ROOT / "tests/e2e/linked-menu-browser.mjs"
    run = ["node", "--disallow-code-generation-from-strings", menu, app, work]
    subprocess.run(run, check=True, timeout=90)
    standalone(game, work)
    subprocess.run([*run, work / "native.json"], check=True, timeout=90)
    subprocess.run(["node", worker, app.parent, work], check=True, timeout=180)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine", type=Path, default=ROOT/"target/release"/("engine.exe" if os.name=="nt" else "engine"))
    p.add_argument("--players", type=Path)
    p.add_argument("--out", type=Path)
    args = p.parse_args()
    with workplace(args.out, "linked-menu-") as work:
        players = args.players.resolve() if args.players else make_players(work / "players")
        client = make_client(args.engine, players, work)
        app, game = build_project(client, work, link_game.Link(FIXTURE))
        verify(app, game, work)


if __name__ == "__main__":
    main()
