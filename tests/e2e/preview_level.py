"""Draw one project through every preview command, at its own level of graphics and at the others.

The project names `compact`, the level for small devices, whose renderer has less than the full one:

- `render.capture` as a still, as views and as a clip, `render.sweep` and `view.diagnose` draw it
  at Compact when nobody names a level, and at each level that `profile` names. The report names
  the level.
- A film and a path trace need the full renderer. They show the project at Standard, or at the
  level above it that `profile` names. Compact and Mobile are refused before anything is drawn.
- Standard of this project gives the picture of the same project without a level, and not Compact's.

Needs scripts/native.sh and scripts/build.sh. Look at the pictures in the output folder too.
"""
import argparse
from pathlib import Path
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from author import Client, root, workplace  # noqa: E402
from visual_diagnostics import binary  # noqa: E402

LEVELS = ["mobile", "compact", "standard", "high", "ultra"]
SMALL = LEVELS[:2]
LENS = dict(eye=[5, 4, 8], target=[0, 1, 0], fov=50)
OTHER = dict(eye=[-6, 3, 7], target=[0, 1, 0], fov=50)
SIZE = [480, 270]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "preview-level-") as out:
        draw(Client(args.engine.resolve(), out / "state"), out)


def draw(c, out):
    stage = out / "project"
    key = lambda: str(uuid.uuid4())
    c("project.create", path=str(stage), template="blank", requestKey=key())
    opened = c("session.open", project=str(stage), requestKey=key())
    c.session = opened["session"]
    patch = lambda base, *ops: c("scene.patch", base=base, ops=list(ops), requestKey=key())["revision"]
    head = lambda: c("session.attach")["revision"]
    budgets = lambda **more: dict(op="game.set", field="budgets", value=dict(rendering=dict(sunShadow=1024, **more)))
    box = lambda name, at, size, color: dict(op="create", id=name, at=at, components={"Visual": dict(kind="box", size=size, color=color, roughness=.55)})
    plain = patch(opened["revision"], dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
                  box("tall", [0, 1.5, 0], [1, 3, 1], "#b08050"), box("low", [2, .5, 1], [2, 1, 1], "#6080a0"), budgets())

    def refused(words, command, **ask):
        try:
            c(command, **ask)
        except RuntimeError as error:
            assert words in str(error), error
        else:
            raise AssertionError(f"{command} took {ask}")

    def film(_revision, **named):
        cut = dict(version=1, title="Level", sensorMm=36, aspect=[16, 9], fps=[24, 1],
                   shots=[dict(id="a", range=[0, 1], tracks=dict(eye=LENS["eye"], target=LENS["target"], focalMm=30))])
        # A plan is made on the newest revision and saved as one more.
        plan = c("film.plan", revision=head(), sequence=cut, width=SIZE[0], height=SIZE[1], temporal=1, spatial=1,
                 warmup=2, outputs=["png"], passes=[], requestKey=key(), **named)["plan"]
        done = c("job.wait", job=c("film.render", plan=plan, requestKey=key())["id"], timeoutMs=280000)
        assert done["state"] == "succeeded", str(done)[:1500]
        return done["result"]["tier"], (stage / done["result"]["imagePath"]).read_bytes()

    def picture(command, **ask):
        def take(revision, **named):
            said = c(command, revision=revision, requestKey=key(), backend="native", **ask, **named)
            assert said["backend"] == "native", said["backend"]
            return said["profile"], Path(said["previews"][0]).read_bytes()
        return take

    def diagnose(revision, **named):
        said = c("view.diagnose", revision=revision, camera=LENS, width=SIZE[0], height=SIZE[1], backend="native", requestKey=key(), **named)
        return said["profile"], binary(c, said["image"])

    ways = dict(
        still=picture("render.capture", camera=LENS, resolution=SIZE),
        views=picture("render.capture", views=[LENS, OTHER], resolution=SIZE),
        clip=picture("render.capture", camera=LENS, frames=2, fps=8, resolution=SIZE),
        sweep=picture("render.sweep", series=[dict(label="a", samples=[dict(tick=0, camera=LENS)])], resolution=SIZE),
        diagnose=diagnose,
        film=film,
        trace=picture("render.capture", camera=LENS, pathTrace=dict(samples=4), resolution=[240, 136]),
    )
    shown = {way: {} for way in ways}

    def show(way, name, revision, level, **named):
        drawn, data = ways[way](revision, **named)
        assert drawn == level, (way, name, drawn, level)
        (out / f"{way}-{name}.png").write_bytes(data)
        shown[way][name] = data

    # A film shows the newest revision, so the project without a level comes first.
    for way in ways:
        show(way, "plain", plain, "standard")
    small = patch(head(), budgets(tier="compact"))
    for way, got in shown.items():
        full = way in ("film", "trace")
        show(way, "own", small, "standard" if full else "compact")
        for level in LEVELS:
            if not (full and level in SMALL):
                show(way, level, small, level, profile=level)
        assert got["standard"] == got["plain"], (way, "Standard differs from a project without a level")
        assert got["own"] == got["standard" if full else "compact"], (way, "the project's own level")
        assert full or got["own"] != got["plain"], (way, "Compact looks like Standard")
        print(way, "drawn at", ", ".join(got), flush=True)

    for level in SMALL:
        refused("choose standard, high or ultra", "render.capture", revision=small, camera=LENS, pathTrace=True, profile=level, requestKey=key())
        refused("profile", "film.direct", revision=small, camera=LENS, action="still", profile=level, requestKey=key())
    refused("mobile", "render.capture", revision=small, camera=LENS, profile="best", requestKey=key())
    print("Every preview has the level it should have")


if __name__ == "__main__":
    main()
