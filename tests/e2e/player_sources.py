"""The engine draws only with a native player that was built from its own sources.

A copy of the player with the mark of other sources stands for one that nobody built again after a
change. It would draw without an error. The engine must refuse its pictures and say what to do, in a
warm and in a cold worker, and must go on with the player that belongs to it.

Needs scripts/build.sh and scripts/native.sh, and a graphics card.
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
from author import Client  # noqa: E402

EXE = ".exe" if os.name == "nt" else ""


def other_player(player, folder, digest):
    """The same program with the mark of other sources, beside the libraries it loads."""
    shutil.copytree(player.parent, folder, ignore=shutil.ignore_patterns("*.symbols", "*.pdb"))
    program = folder / player.name
    data = program.read_bytes()
    mark = player_sources.PREFIX + player_sources.read(program).encode()
    assert data.count(mark), "the player carries no mark"
    program.write_bytes(data.replace(mark, player_sources.PREFIX + digest.encode()))
    if sys.platform == "darwin":
        subprocess.run(["codesign", "--force", "--sign", "-", program], check=True, capture_output=True)
    return program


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
    project.client("session.close", requestKey="close")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=ROOT / f"target/release/engine{EXE}")
    parser.add_argument("--player", type=Path, default=ROOT / f"target/native/authoring/psychoengine-player{EXE}")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        verify(args.engine.resolve(), args.player.resolve(), Path(folder).resolve())
    print("OK player sources")


if __name__ == "__main__":
    main()
