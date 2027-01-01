"""Compile Fluid Studio programs via the CLI and compare their actual GPU results.

Run with scripts/with-env python3 tests/e2e/fluid_venom.py --engine target/release/engine.
Use --author-only on a machine without a graphics card.
"""
import argparse
import hashlib
import json
import zlib
from pathlib import Path
import re

from fluid_studio import Client, FIRE, refused, root, spread, workplace


TYPED_FIRE = """pub fn run(_state: str, input: str) -> Result<str, str> {
    let s = Studio.new(input)
    let fuel = s.number("fuel", 0.6)
    s.fluid(cell: 0.04, seconds: 1.0)
    s.ground()
    s.source("fire", sphere(0.2).at([0.0, 0.2, 0.0]), fuel: fuel, heat: 1300.0, smoke: 0.2)
    s.log("building fire")
    s.finish()
}
"""

PROGRAM = """pub fn run(_state: str, input: str) -> Result<str, str> {
    let s = Studio.new(input)
    let hot = s.flag("hot", true)
    let color = s.text("color", "#e09077")
    let size = s.number("size", 0.05)
    let path: Vec<Key> = [key(0.0, [0.0, 0.0, 0.0]), key(0.5, [1.0, 0.0, 0.0])]
    let shape = ring(0.2, size).turn([0.0, 0.0, 30.0]).path(path)
    s.fluid(cell: 0.02, seconds: 1.0, fps: 24.0, air: 290.0)
    s.source("ring", shape, smoke: 1.0, heat: if hot { 300.0 } else { 10.0 })
    s.collider("post", box(0.15, 0.6, 0.25))
    s.look(smoke: color)
    s.push(at: [0.2, 0.3, 0.1], axis: [1.0, 0.0, 0.0])
    s.vortex(strength: 1.1)
    s.attract(radius: 0.7)
    s.drag(start: 0.1, stop: 0.9)
    s.shock(seconds: 0.8, speed: 6.0)
    s.repeat(seconds: 1.5)
    s.finish()
}
"""


def check_volume(c, folder, revision, digest):
    """One shot held at frame two, placed in a scene and verified on disk."""
    request = dict(base=revision, id="sample", frames=8, volumeEdge=24,
                   holdFrom=2, heatRange=[450, 1300], ease=2)
    refused(lambda: c("fluid.bake", size=512, requestKey="mixed", **request), "invalid_request")
    baked = c("fluid.bake", entity="column", position=[1, 2, 3], requestKey="volume", **request)
    report = baked["volume"]
    assert report["digest"] == digest and report["frames"][:2] == [2, 2], report
    assert report["frames"][-1] == 24 and report["info"]["heat"] == [450, 1300], report
    assert baked["voxelBytes"] == 8 * 24**3 * 4
    checked = c("asset.inspect", id=baked["asset"], revision=baked["revision"], verify=True)
    record = checked["asset"]
    assert record["format"] == "volume" and record["settings"]["volume"] == report
    c("workspace.sync", base=baked["revision"], requestKey="volume-sync")
    scene = json.loads((folder / "scenes/main.scene.json").read_bytes())
    column, = [e["components"] for e in scene["entities"] if e["id"] == "column"]
    assert column["Transform"]["translation"] == [1, 2, 3]
    assert column["Gas"]["asset"] == baked["asset"] and "Emitter" not in column
    data = (folder / record["source"]).read_bytes()
    assert data[:8] == b"PEGAS001" and hashlib.sha256(data).hexdigest() == checked["sha256"]
    end = 12 + int.from_bytes(data[8:12], "little")
    assert json.loads(data[12:end]) == report["info"]
    pixels = zlib.decompress(data[end:])
    stride = 24**3 * 4
    assert len(pixels) == baked["voxelBytes"] and max(pixels[0::4]) > 0
    assert pixels[:stride] == pixels[stride:2*stride]


def run(engine, out, author_only):
    c = Client(engine, out / "state")
    folder = out / "project"
    c("project.create", template="blank", id="smoke", path=str(folder), requestKey="new")
    opened = c("session.open", project=str(folder), branch="main", requestKey="open")
    c.session = opened["session"]

    def head():
        return c("session.attach")["revision"]

    def check(**args):
        return c("fluid.build", id="pilot", dryRun=True, base=opened["revision"], **args)

    for path in sorted((root / "plugins/fluid-studio/recipes").glob("*.venom")):
        expected = check(source=path.read_text())
        (folder / path.name).write_text(path.read_text())
        made = check(path=path.name)
        assert made == expected, (path.name, made, expected)
        if path.stem == "thrown-earth":
            assert made["seconds"] == 5.5 and made["params"]["streaks"] == 340
        print(path.name, made["seconds"], made["params"])
    guide = c("guide", topic="fluid")["guide"]
    source, = re.findall(r"```venom\n([\s\S]+?)```", guide)
    assert check(source=source)["params"] == {"size": 0.2}
    choices = {"hot": False, "color": "#a8c0f1", "size": 0.1}
    made = check(source=PROGRAM, params=choices)
    assert made["params"] == choices and made["seconds"] == 1.5, made
    refused(lambda: check(source=PROGRAM, params={"size": "fine"}), "bad_param")
    refused(lambda: check(source=PROGRAM, params={"colour": "#ccffcc"}), "unknown_param")
    refused(lambda: check(source=TYPED_FIRE.replace("s.ground()", "s.unknown()")), "script_refused")
    refused(lambda: check(source=TYPED_FIRE.replace("s.ground()", 'let _ = std.sys.Fs.exists("game.json")')),
            "script_refused")
    refused(lambda: check(source=TYPED_FIRE.replace("s.finish()", '.Ok("{}")')), "recipe_failed")
    issue = refused(lambda: check(source=TYPED_FIRE.replace("smoke: 0.2", "smoke: -0.2")), "bad_value")
    assert "'line': 6" in issue, issue
    assert head() == opened["revision"]
    print("Program options, guide, failures and unchanged revision verified.")

    def stage(key, **args):
        before = head()
        draft = c("fluid.build", id="sample", base=before, stage=True, requestKey=key, **args)
        assert head() == before and draft["logs"] == ["building fire"], draft
        return c("tx.commit", base=before, stageId=draft["stageId"], requestKey="commit-" + key)

    current = stage("stage", source=TYPED_FIRE)
    saved = c("fluid.inspect", id="sample", what="recipe")
    assert saved["source"] == TYPED_FIRE and saved["params"] == {"fuel": .6}
    stage("override", params={"fuel": 1.2})
    assert c("fluid.inspect", id="sample", what="recipe")["params"] == {"fuel": 1.2}
    assert c("fluid.inspect", id="sample", what="recipe", revision=current["revision"])["params"] == {"fuel": .6}
    stage("restore", params={"fuel": None})
    assert c("fluid.inspect", id="sample", what="recipe")["params"] == {"fuel": .6}
    print("Saved recipe and revisions verified.")
    if author_only:
        return

    old = c("fluid.build", id="legacy", base=head(), source=FIRE, waitMs=250000, requestKey="legacy")
    old_images = [Path(path).read_bytes() for path in old["previews"]]
    first = c("fluid.build", id="sample", base=head(), waitMs=250000, requestKey="first")
    assert first["digest"] == old["digest"], (first, old)
    assert old_images == [Path(path).read_bytes() for path in first["previews"]]
    assert first["hottest"] > 1000 and spread(first["previews"][0]) > 60, first
    numbers = c("fluid.inspect", id="sample", what="numbers", limit=100)
    assert numbers["digest"] == first["digest"] and len(numbers["rows"]) == 25, numbers
    check_volume(c, folder, head(), first["digest"])
    film = c("fluid.bake", base=head(), id="sample", ease=2, size=512, frames=16, waitMs=250000, requestKey="bake")
    assert film["emitter"]["simulation"]["sheet"]["ease"] == 2 and spread(film["previews"][0]) > 60, film
    print("GPU simulation, images, measurements, placed volume and film verified.", first["digest"], film["sheet"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--author-only", action="store_true")
    options = parser.parse_args()
    with workplace(options.out, "fluid-venom-") as directory:
        run(options.engine.resolve(), directory, options.author_only)
