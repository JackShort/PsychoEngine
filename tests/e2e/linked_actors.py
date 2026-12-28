"""ER-183. Linked desktop and browser actors respect Driver.receive and direct lookup.

    scripts/with-env python3 -B tests/e2e/linked_actors.py --engine target/release/engine

The optional --players tree must be built with the linked-actors binding.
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
from author import await_build, workplace
from linked_menu import make_client, make_players

FIXTURE = ROOT / "tests/fixtures/linked-actors/binding.json"
COUNT = 24265


def actor(name, position, receive=False, tags=(), **components):
    pose = dict(translation=position, rotation=[0, 0, 0, 1], scale=[1, 1, 1])
    parts = dict(Transform=pose, Driver=dict(receive=receive), **components)
    return dict(id=name, name=name, tags=list(tags), components=parts)


def make_scene():
    # Incoming order deliberately differs from script order. Name lookup and
    # component reads must include non-recipients without enlarging broadcasts.
    entities = [
        actor("zulu", [0, 1, 0], True),
        actor("mothership", [1, 2, 3], tags=["flag"],
              Light=dict(color="#ff8042", radius=5, lumens=900)),
        actor("reserve", [0, 1, 2]),
        actor("wall", [12, 1, 2], Body=dict(kind="static", terrain=False,
              shape=dict(type="box", halfExtents=[1, 1, 1]))),
        actor("camera", [0, 3, 12], True, Camera=dict(target=[0, 1, 0], fov=50)),
        actor("alpha", [0, 1, 0], True),
    ]
    entities[2]["components"]["Driver"]["pool"] = "hangar"
    entities.extend(actor(f"shell{i:05d}", [i % 128, 0, i // 128]) for i in range(COUNT - len(entities)))
    return dict(schema=1, scene="main", entities=entities)


def build_project(client, work):
    project = work / "project"
    link = link_game.Link(FIXTURE)
    client("project.create", path=str(project), id=link.game, template="blank", requestKey="create")
    file = project / "game.json"
    game = json.loads(file.read_text())
    game.update(name="Silent actors", rules=link.rules, scene="main", seed=19,
                budgets=dict(target="web", world=dict(entities=COUNT),
                             simulation=dict(sdkSlots=COUNT, receivingActors=3)),
                terrain=dict(form="flat", elevation=0, water="dry"),
                play=dict(controls=dict(move=False), sdk=dict(version=1), state={}))
    file.write_text(json.dumps(game))
    (project / "scripts" / (link.rules + ".venom")).write_text(link.script())
    scene = make_scene()
    scene_file = project / "scenes/main.scene.json"
    scene_file.write_text(json.dumps(scene, separators=(",", ":")))
    opened = client("session.open", project=str(project), branch="main", requestKey="session")
    client.session = opened["session"]
    job = await_build(client, client("build.create", revision=opened["revision"], requestKey="build"))
    assert job["state"] == "succeeded", str(job)[:1800]
    build = job.get("result", job)["build"]
    client("build.verify", build=build)
    client("export.web", build=build, path="dist/web", requestKey="web")
    app = project / "dist/web" / ("app-" + build)
    assert not (app / "scripts/game.wasm").exists()
    assert link.script().strip() in (app / "orders.venom").read_text()
    assert json.loads(scene_file.read_text()) == scene
    native = client("export.native", build=build, path="dist/desktop", requestKey="desktop")
    assert not native.get("gameLibrary"), native
    return app, Path(native["executable"])


def verify(app, game, work):
    packed = work/"compressed"
    shutil.copytree(game.parent, packed, ignore=shutil.ignore_patterns("content"))
    subprocess.run(["node", "--disallow-code-generation-from-strings",
                    ROOT/"tests/e2e/linked-actors.mjs", app, work, game.parent/"content", packed/"content"],
                   check=True, timeout=300)
    expected = json.loads((work/"browser.json").read_text())
    missing = work/"no-tools"
    env = dict(HOME=str(work), USERPROFILE=str(work), ENGINE_HOME=str(missing),
               PATH=str(missing), VENOM_BIN=str(missing/"venom"), BLOOD_STD_STORE=str(missing))
    for name in ("SystemRoot", "WINDIR", "TEMP", "TMPDIR"):
        if name in os.environ:
            env[name] = os.environ[name]
    verify_desktop(game, work, "plain", env, expected)
    verify_desktop(packed/game.name, work, "packed", env, expected)
    damaged = packed/"content/world.json.br"
    data = bytearray(damaged.read_bytes())
    data[len(data)//2] ^= 1
    damaged.write_bytes(data)
    verify_desktop(packed/game.name, work, "damaged", env, expected)


def verify_desktop(game, work, name, env, expected):
    report = work/f"report-{name}.json"
    p = subprocess.run([game, "--route", work/"route.json", "--report", report,
                        "--data", work/f"userdata-{name}"], cwd=work, env=env, capture_output=True,
                       text=True, timeout=300)
    if name == "damaged":
        assert p.returncode > 0 and "world.json" in p.stderr, (p.returncode, p.stderr[-800:], p.stdout[-600:])
        return
    assert p.returncode == 0, (p.stderr[-2200:], p.stdout[-600:])
    result = json.loads(report.read_text())
    assert result["restored"] and result["verdict"] == "pass", result
    assert result["status"]["entities"] == COUNT and result["status"]["tick"] == 6, result["status"]
    assert result["recording"] == expected["recording"], result["recording"]
    assert result["digest"] == expected["digest"], result
    assert len(result["checkpoints"]) == 3 and all(c["match"] for c in result["checkpoints"]), result
    for checkpoint in result["checkpoints"]:
        assert checkpoint["at"] == expected["checkpoints"][checkpoint["tick"]], checkpoint
    print(f"{COUNT} entities, {name} linked desktop route, rewind and restore: {result['digest']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release"/("engine.exe" if os.name=="nt" else "engine"))
    parser.add_argument("--players", type=Path)
    parser.add_argument("--browser", action="store_true", help="also test both delivery paths on WebGPU")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "linked-receivers-") as work:
        players = args.players.resolve() if args.players else make_players(work / "players", fixture=FIXTURE)
        client = make_client(args.engine, players, work)
        app, game = build_project(client, work)
        verify(app, game, work)
        if args.browser:
            subprocess.run(["node", ROOT/"tests/e2e/linked-actors-delivery.mjs", app.parent],
                           check=True, timeout=150)


if __name__ == "__main__":
    main()
