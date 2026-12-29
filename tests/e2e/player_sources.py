"""The engine uses only players that were built from its own sources.

A copy of a player with the mark of other sources stands for one that nobody built again after a
change. It would draw without an error. The engine must refuse it and say what to do. The native
player is tried in a warm and in a cold worker, and the engine must go on with the one that belongs to
it. The browser player is refused before it goes into a build, and a finished build is refused by an
engine from other sources.

Needs scripts/build.sh and scripts/native.sh, and a graphics card. No browser is started.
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
sys.path.insert(0, str(ROOT / "scripts"))
import player_sources  # noqa: E402
from author import Client, await_build  # noqa: E402

EXE = ".exe" if os.name == "nt" else ""


def with_other_mark(program, digest, package=player_sources.PLAYER):
    data = program.read_bytes()
    prefix = player_sources.PREFIXES[package]
    mark = prefix + player_sources.read(program, package).encode()
    assert data.count(mark), f"{program} carries no mark"
    program.write_bytes(data.replace(mark, prefix + digest.encode()))
    if sys.platform == "darwin" and program.suffix != ".wasm":
        subprocess.run(["codesign", "--force", "--sign", "-", program], check=True, capture_output=True)
    return program


def other_player(player, folder, digest):
    """The same program with the mark of other sources, beside the libraries it loads."""
    shutil.copytree(player.parent, folder, ignore=shutil.ignore_patterns("*.symbols", "*.pdb"))
    return with_other_mark(folder / player.name, digest)


class Project:
    def __init__(self, engine, folder):
        shutil.copytree(ROOT / "tests/fixtures/first-game", folder)
        self.folder, self.count = folder, 0
        self.client = Client(engine, folder.parent / "state")
        self.client.env["ENGINE_HOME"] = str(ROOT)
        self.client.session = self.client("session.open", project=str(folder), branch="main", requestKey="open")["session"]

    def picture(self, player, **more):
        self.count += 1
        self.client.env["PSYCHOENGINE_PLAYER_BIN"] = str(player)
        got = self.client("render.capture", backend="native", tick=3, resolution=[160, 90],
                          requestKey=f"shot{self.count}", **more)
        return got["image"]["digest"]

    def refused(self, player, **more):
        before = self.pictures()
        try:
            digest = self.picture(player, **more)
        except RuntimeError as error:
            text = str(error)
        else:
            raise AssertionError(f"a picture of an outdated player was used: {digest}")
        assert "outdated_player" in text and str(player) in text, text
        assert "was built from other sources than this engine" in text, text
        assert "./scripts/" in text and "PSYCHOENGINE_PLAYER_BIN names this player" in text, text
        assert self.pictures() == before, "a refused request kept a picture"
        # The same request goes to the next player, so the fault was not kept as its answer
        self.count -= 1
        return text

    def pictures(self):
        return sorted(p.name for p in (self.folder / ".engine").rglob("*.png") if "previews" in p.parts)


def verify(engine, player, folder):
    ours = player_sources.read(engine)
    assert ours and ours == player_sources.read(player), "build the engine and the player from this checkout first"
    others = {name: other_player(player, folder / name, digest)
              for name, digest in (("other", "e" * 64), ("unmarked", "0" * 64))}
    project = Project(engine, folder / "game")
    drawn = project.picture(player)
    for name, program in others.items():
        print(name, project.refused(program).splitlines()[1][:600])
        # The same player again, and the one that belongs to the engine after it
        project.refused(program)
        assert project.picture(player) == drawn, name
    # Asked about its players, the engine finds the same without starting one
    told = subprocess.run([engine, "doctor"], capture_output=True, text=True, timeout=120, cwd=ROOT,
                          env=dict(os.environ, ENGINE_HOME=str(ROOT), PSYCHOENGINE_PLAYER_BIN=str(others["other"])))
    assert json.loads(told.stdout)["checkout"]["nativePlayerStale"] is True, told.stdout[-600:]
    # The window of `pe play` says nothing that the engine reads, so it asks the file
    played = subprocess.run([engine, "play", str(project.folder), "--desktop"], capture_output=True, text=True,
                            timeout=120, env=dict(os.environ, ENGINE_HOME=str(ROOT), PSYCHOENGINE_PLAYER_BIN=str(others["other"])))
    assert played.returncode and "outdated_player" in played.stdout + played.stderr, played
    project.client("session.close", requestKey="close")


def home_with(client, folder):
    """This checkout with another browser player in its target/client."""
    (folder / "target").mkdir(parents=True)
    for source, into in ((ROOT, folder), (ROOT / "target", folder / "target")):
        for item in source.iterdir():
            if item != ROOT / "target" and item != ROOT / "target/client":
                (into / item.name).symlink_to(item, item.is_dir())
    (folder / "target/client").symlink_to(client, True)
    return folder


def verify_web(engine, web, folder):
    """The browser player: before it goes into a build, and before a finished build is played."""
    ours = player_sources.read(engine, player_sources.WEB_PLAYER)
    assert ours and ours == player_sources.read(web / "player_bg.wasm", player_sources.WEB_PLAYER), \
        "build the engine and the browser player from this checkout first"
    project = Project(engine, folder / "web-game")
    client = project.client

    def refused(operation, **arguments):
        try:
            got = client(operation, **arguments)
            if operation == "build.create":
                got = await_build(client, got)
                if got["state"] == "failed":
                    raise RuntimeError(f"failed\n{got['error']}")
        except RuntimeError as error:
            assert "outdated_player" in str(error), error
            return str(error)
        raise AssertionError(f"{operation} used an outdated browser player: {got}")

    for name, digest in (("other", "e" * 64), ("unmarked", "0" * 64)):
        old = folder / f"web-{name}"
        shutil.copytree(web, old)
        # Older than the engine, as one is that nobody built again
        before = engine.stat().st_mtime - 3600
        os.utime(with_other_mark(old / "player_bg.wasm", digest, player_sources.WEB_PLAYER), (before, before))
        client.env["ENGINE_HOME"] = str(home_with(old, folder / f"home-{name}"))
        text = refused("build.create", requestKey=f"build {name}")
        assert "The browser player" in text and "The player is the older one. Build it again with ./scripts/wasm.sh web" in text, text
        print("web", name, text.splitlines()[1][:600])
    # The player with threads is another file, and a variable can name it
    client.env.update(ENGINE_HOME=str(ROOT), PE_WEB_THREADS="1", PE_WEB_CLIENT=str(old))
    text = refused("build.create", requestKey="build threads")
    assert "PE_WEB_CLIENT names this player" in text and "PE_WEB_THREADS=1 ./scripts/wasm.sh web" in text, text
    del client.env["PE_WEB_THREADS"], client.env["PE_WEB_CLIENT"]
    build = await_build(client, client("build.create", requestKey="build ours"))["result"]["build"]
    # The engine was built again after a change, and the build is still there
    client.binary = with_other_mark(Path(shutil.copy(engine, folder / f"later-engine{EXE}")), "d" * 64, player_sources.WEB_PLAYER)
    text = refused("runtime.open", build=build, requestKey="play")
    assert build in text and "build.create" in text, text
    print("web build", text.splitlines()[1][:600])
    told = subprocess.run([client.binary, "doctor"], capture_output=True, text=True, timeout=120, cwd=ROOT,
                          env=dict(os.environ, ENGINE_HOME=str(ROOT)))
    checkout = json.loads(told.stdout)["checkout"]
    assert checkout["playerStale"] is True and "wasm.sh web" in checkout["playerAction"], checkout
    client.binary = engine
    client("session.close", requestKey="close")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=ROOT / f"target/release/engine{EXE}")
    parser.add_argument("--player", type=Path, default=ROOT / f"target/native/authoring/psychoengine-player{EXE}")
    parser.add_argument("--web", type=Path, default=ROOT / "target/client")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        verify(args.engine.resolve(), args.player.resolve(), Path(folder).resolve())
        verify_web(args.engine.resolve(), args.web.resolve(), Path(folder).resolve())
    print("OK player sources")


if __name__ == "__main__":
    main()
