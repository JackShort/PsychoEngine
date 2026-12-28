"""Build a monitor and an optical camera, then test their pixels and histories in Chromium."""
import argparse
from pathlib import Path
import subprocess

from virtual_texturing import Client, build, root, workplace


def place(entity, location, components):
    return dict(op="create", id=entity, at=location, components=components)


def panel(color, width, height, **options):
    return dict(Visual=dict(kind="box", size=[width, height, 0.1], color=color, **options))


def author(engine, out):
    stage = out / "project"
    c = Client(engine, out / "state")
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#303030")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 6])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2, 0], fov=45)),
        # The third hidden entity covers the entire red panel, beyond the two inline GPU exclusions.
        place("feed", [12, 2, 6], dict(RenderTarget=dict(
            target=[12, 2, 0], fov=35, size=[256, 144], mode="monitor", every=0,
            hide=["wall", "feed", "occluder"]))),
        place("scope", [0, 2, 6], dict(RenderTarget=dict(
            target=[0, 2, 0], fov=45, size=[160, 144], mode="optical", active=False, taa=True))),
        place("wall", [0, 2, 0], panel("#ffffff", 5, 3, renderTarget="feed")),
        place("occluder", [12, 2, 1], panel("#00ff00", 8, 4, emission=1)),
        place("red", [12, 2, 0], panel("#ff0000", 10, 5, emission=1)),
        place("blue", [24, 2, 0], panel("#0000ff", 10, 5, emission=1)),
    ]
    rev = c("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]
    return Path(build(c, stage, rev)["app"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "render-targets-") as out:
        app = author(args.engine.resolve(), out)
        subprocess.run(["node", str(Path(__file__).with_name("render-targets.mjs")), str(app), str(out)],
                       check=True, cwd=root)


if __name__ == "__main__":
    main()
