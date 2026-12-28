"""Cook a pinned, windblown flag and inspect its silhouette in the exported player."""
import argparse
import subprocess
from pathlib import Path

from virtual_texturing import Client, build, root, walls, workplace


def check(engine, out):
    c, stage = Client(engine, out / "state"), out / "game"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    source = stage / "assets/flag.glb"
    source.parent.mkdir(exist_ok=True)
    walls(source)
    base = c("asset.import", base=opened["revision"], id="flag", path="assets/flag.glb",
             author="Engine test", license="Original generated fixture", distribute=True, requestKey="flag",
             settings=dict(visual=True, textureEdge=512, liveCloth=dict(wind=[1, 0, -1.5])))["revision"]
    ops = [dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
           dict(op="game.set", field="environment", value=dict(sun=[.3, .6, .7])),
           dict(op="create", id="flag", at=[0, 0, 0], components={"Visual": dict(kind="model", asset="flag")})]
    rev = c("scene.patch", base=base, ops=ops, requestKey="scene")["revision"]
    app = build(c, stage, rev)["app"]
    subprocess.run(["node", "tests/e2e/live-cloth.mjs", app], cwd=root, check=True, timeout=300)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "live-cloth-") as out:
        check(args.engine.resolve(), out)
