"""Run every authoring program of the examples and look at what each one did.

A program runs with script.run on a project of its own, on the stage of cinema-arch.venom or in a copy of an example game.
One that builds something must change the project, and its game must then play for a second without an error. A new file
under examples/programs or plugins/*/examples runs on a blank project, so it only needs a row here if it wants input.
The programs and scripts that the engine prints in its guides and descriptions run too, under the name printed.
Run with scripts/with-env after scripts/build.sh, and after scripts/native.sh for the programs that draw. Names after the
options choose single programs.
"""
import argparse
import json
from pathlib import Path
import re
import shutil
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from author import Client, program_inputs, root, with_libraries, workplace  # noqa: E402
from model_import_levels import grid  # noqa: E402
from model_locomotion import robot  # noqa: E402

PROGRAMS = root / "examples/programs"

# These cannot run here. A test that runs one of them is named, and has to mention it.
LEFT_OUT = {
    "default": "a game script, not an authoring program",
    "audio-loop": "tests/plugins/audio.py",
    "dress-character": "tests/plugins/model_character_script.py",
    "cinema-cues": "needs a rendered film",
    "cinema-monitor": "needs a rendered film",
    "audio-graph-ab": "needs a game that runs in a player",
    "network-game": "needs an exported build for the browser",
    "network-check": "needs an exported build for the browser",
}

# Programs that draw. They run when scripts/native.sh has built the authoring player.
DRAWING = ("light-study", "vfx/sweep", "vfx/compare")
PLAYER = root / "target/native/authoring/psychoengine-player"

# Programs that work on the film and the take of cinema-arch.venom, with their input.
ON_STAGE = {
    "camera-arm": {}, "cinema-attach": {}, "cinema-clipping": {}, "cinema-contact": {}, "cinema-focus": {},
    "cinema-lighting": {}, "cinema-motion": {}, "cinema-render": {}, "cinema-review": {}, "cinema-sampling": {},
}

# Programs that work in a copy of an example game.
IN_GAME = {"cinema-check": "periastron", "cinema-levels": "witchlight"}

# Example games, with a light whose change by hand has to outlast a build of their scene.
RECIPES = {"witchlight": "lantern", "after-hours": "keylight", "low-signal": "lamp", "periastron": "rim"}

# Whole scenes with a game script and libraries, which scripts/author.py puts together. Each row is one input.
SCENES = {"fluids/study": [{"data": {"name": name}} for name in ("fountain", "fire", "mud")]}

# Programs that measure something and change nothing, with what the answer must show.
MEASURES = {
    "vfx/field": lambda answer: answer["withField"]["rise"] > 2 * answer["withFallback"]["rise"] > 0,
    "vfx/repair": lambda answer: answer["after"]["pass"] and not answer["before"]["pass"],
}

# A description of a site for the planner of districts.
HOLLOW = {
    "map": True,
    "recipe": {
        "version": 1, "id": "hollow", "bounds": [-24, -18, 24, 18], "seed": 490, "season": "summer",
        "roads": [{"id": "way", "points": [[-21, 0], [1, 0], [21, 4]], "width": 3.6, "segments": 36}],
        "blocks": [{"id": "cottages", "lots": 2, "region": [-20, -13, -4, -3]}],
    },
}


class Stage:
    """One project with a session, and script.run in it."""

    def __init__(self, engine, folder, copy=None):
        self.client = Client(engine, folder / "state")
        project = folder / "project"
        if copy:
            shutil.copytree(root / "examples" / copy, project)
        else:
            self.client("project.create", template="blank", id="scratch", path=str(project), requestKey="create")
        self.client.session = self.client("session.open", project=str(project), branch="main", requestKey="open")["session"]
        self.runs = 0

    def head(self):
        return self.client("session.attach")["revision"]

    def run(self, source, given):
        """Returns the answer of the program and whether the project changed."""
        self.runs += 1
        before = self.head()
        answer = self.client("script.run", source=source, input=given, byHand=False, requestKey=f"run-{self.runs}")["result"]
        # The last run.step of a program says how far its game was meant to come.
        steps = re.findall(r'"op": ?"run\.step", ?"args": ?\{[^{}]*"ticks": ?(\d+)', source)
        if len(steps) == 1 and isinstance(answer, dict) and "tick" in answer:
            assert answer["tick"] == int(steps[0]), f"the game stopped at tick {answer['tick']} of {steps[0]}"
        return answer, self.head() != before

    def plays(self, ticks=60):
        """The game of the project runs without an error."""
        run = self.client("run.start", revision=self.head(), requestKey=f"play-{self.runs}")["run"]
        end = self.client("run.step", run=run, expectedTick=0, ticks=ticks, requestKey=f"step-{self.runs}")
        assert end["error"] is None and (end["tick"] == ticks or end["ended"]), (end["tick"], end["error"])


def between(text, start, end):
    """The part of a guide from `start` up to `end`."""
    at = text.index(start)
    return text[at:text.index(end, at)]


def check_printed(stage):
    """The engine shows these to an agent, which copies them."""
    ask = stage.client
    answer, changed = stage.run(ask("sdk.types", part="authoring")["declarations"], {})
    assert changed and "box" in [row["id"] for row in answer["actors"]], answer
    for source in (ask("describe", name="script.run")["examples"][0]["source"],
                   re.search(r"```venom\n(.*?)```", ask("guide", topic="scripts")["guide"], re.S)[1]):
        answer, changed = stage.run(source, {})
        assert [row["id"] for row in answer["rows"]] == ["box"] and not changed, answer

    seat = ask("describe", name="model.build")["examples"][0]
    built = ask("model.build", base=stage.head(), id=seat["id"], source=seat["source"], views=[], dryRun=True)
    assert built["partCount"] == 2 and built["report"]["ok"], built
    fire = ask("describe", name="fluid.build")["examples"][0]
    assert ask("fluid.build", base=stage.head(), id=fire["id"], source=fire["source"], dryRun=True)["dryRun"]

    controls = ask("describe", name="gameplay.controls")
    travel = between(ask("guide", topic="levels")["guide"], "@derive(std.Json)\nstruct Ref", "\n\nSending")
    scripts = [
        between(ask("guide", topic="gameplay")["guide"], "@derive(std.Json)\npub struct State", "\n\nState keeps"),
        "@derive(std.Json)\npub struct State { pub turns: f32 = 0.0f32, pub open: bool = false }\n"
        "pub fn step(mut s: State, mut f: pe.Frame) {\n" + controls["script"] + "\n}\n",
        "@derive(std.Json)\npub struct State { pub key: bool = false }\n" + travel,
    ]
    assert controls["example"].startswith("controls([action(\"crank\""), controls["example"]
    keys = [{"id": name, "label": name, "key": key} for name, key in (("use", "KeyF"), ("crank", "Space"), ("drawer", "KeyE"))]
    for i, source in enumerate(scripts):
        ask("scene.patch", base=stage.head(), requestKey=f"script-{i}", ops=[
            {"op": "script.set", "id": "game", "source": source},
            {"op": "game.set", "field": "play.controls", "value": {"move": False, "actions": keys}},
            {"op": "game.set", "field": "play.state", "value": {}},
            *([] if i else [{"op": "create", "id": "gate", "components": {"Visual": {"kind": "box"}, "Driver": {}}}]),
        ])
        stage.runs += 1
        stage.plays()


def name_of(path):
    """`cutscene` for a program of the engine and `vfx/rosette` for one of a plugin."""
    return path.stem if path.parent == PROGRAMS else f"{path.parents[1].name}/{path.stem}"


def programs():
    paths = [*PROGRAMS.glob("*.venom"), *root.glob("plugins/*/examples/*.venom")]
    return {name_of(path): path for path in sorted(paths) if not path.name.endswith(".game.venom")}


def check_left_out(found):
    for name, reason in LEFT_OUT.items():
        assert name in found, f"{name} is gone, remove it from LEFT_OUT"
        if reason.endswith(".py"):
            assert name in (root / reason).read_text(), f"{reason} does not run {name}"
    for name in (*DRAWING, *ON_STAGE, *IN_GAME, *SCENES):
        assert name in found, f"{name} is gone, remove it from this test"


def run(engine, out, only):
    found = programs()
    check_left_out(found)
    failed = []
    count = 0

    def tried(name, work):
        nonlocal count
        if only and name not in only:
            return
        start = time.monotonic()
        try:
            work()
        except (RuntimeError, AssertionError) as error:
            failed.append(name)
            print("FAILED", name, str(error).replace("\\n", "\n")[:1500], flush=True)
        else:
            count += 1
            print(f"{name} {time.monotonic() - start:.1f} s", flush=True)

    def folder(name):
        path = out / name.replace("/", "-")
        path.mkdir()
        return path

    def builds(name, given=None, label=None):
        """On a blank project: the program must change it, or return an effect to put into it. Then the game must play."""
        stage = Stage(engine, folder(label or name))
        answer, changed = stage.run(found[name].read_text(), given or {})
        if name in MEASURES:
            assert MEASURES[name](answer) and not changed, answer
            return
        if not changed:
            effect = answer.get("effect") or answer.get("settings", {}).get("effect")
            assert effect, "it left the project as it was and returned no effect"
            stage.client("vfx.configure", base=stage.head(), value={"effect": effect}, requestKey="effect")
        stage.plays()

    def scene(name, given, label):
        stage = Stage(engine, folder(label))
        _, changed = stage.run(with_libraries(found[name]), {**program_inputs(found[name]), **given})
        assert changed, "it left the project as it was"
        stage.plays()

    if not only or only & {"cinema-arch", "light-study", *ON_STAGE}:
        arch = Stage(engine, folder("arch"))

        def stage():
            _, changed = arch.run(found["cinema-arch"].read_text(), {})
            assert changed, "it left the project as it was"
            arch.plays()

        tried("cinema-arch", stage) if not only or "cinema-arch" in only else stage()
        for name, given in ON_STAGE.items():
            def on_stage(name=name, given=given):
                source = found[name].read_text()
                answer, changed = arch.run(source, given)
                # A plan of a film is a document of the project. Nothing else may change.
                assert answer and changed == ("film.plan" in source), answer
            tried(name, on_stage)

        def light_study():
            answer, _ = arch.run(found["light-study"].read_text(), {})
            assert answer["pass"] and answer["checks"], answer

        if PLAYER.exists():
            tried("light-study", light_study)

    def sweep():
        answer, changed = Stage(engine, folder("sweep")).run(found["vfx/sweep"].read_text(), {})
        assert answer["tiles"] == 12 and changed, answer

    def compare():
        """An effect looks like itself and not like another one, so the pictures show it."""
        stage = Stage(engine, folder("compare"))
        for other in ("campfire", "waterfall"):
            given = {"left": {"preset": "campfire"}, "right": {"preset": other}}
            answer, _ = stage.run(found["vfx/compare"].read_text(), given)
            seen = [pair["difference"]["fraction"] for pair in answer["pairs"]]
            assert answer["pass"] == (other == "campfire") and (max(seen) > 0.005) == (other != "campfire"), (other, seen)
        # The tiles keep what they were drawn from, so a comparison knows that the last one had another seed.
        series = [{"seed": seed, "samples": [{"tick": 1, "label": "start"}]} for seed in (1, 1, 2)]
        tiles = stage.client("render.sweep", series=series, resolution=[160, 90], requestKey="seeds")["tiles"]
        pairs = [stage.client("view.compare", left=tiles[0]["image"], right=tile["image"]) for tile in tiles[1:]]
        assert [pair["conditionsMatch"] for pair in pairs] == [True, False], pairs

    if PLAYER.exists():
        tried("vfx/sweep", sweep)
        tried("vfx/compare", compare)
    elif not only or only & {*DRAWING}:
        print("left out without the authoring player:", ", ".join(DRAWING))

    for name, game in IN_GAME.items():
        def in_game(name=name, game=game):
            answer, changed = Stage(engine, folder(name), game).run(found[name].read_text(), {})
            assert answer and not changed, answer
        tried(name, in_game)

    def routes_pass(stage):
        stage.plays()
        for route in stage.client("route.list")["routes"]:
            assert stage.client("route.play", route=route["id"], requestKey=route["id"])["verdict"] == "pass", route["id"]

    def recipe(name, lamp):
        """The scene that is stored is the one of the recipe. What somebody changes stays through a build."""
        stage = Stage(engine, folder(name), name)
        head = stage.head()
        told = stage.client("scene.build", base=head, requestKey="again")["details"]
        assert not {"added", "changed", "removed", "settings"} & told.keys() and not told["edits"], told
        stage.client("scene.patch", base=stage.head(), requestKey="move", ops=[
            {"op": "set", "entity": lamp, "component": "Light", "field": "lumens", "value": 123.0}])
        told = stage.client("scene.build", base=stage.head(), requestKey="after")["details"]
        kept = stage.client("scene.recipe")["edits"]["things"]
        assert told["edits"] == 1 and list(kept) == [lamp], (told, kept)
        stage.client("scene.build", base=stage.head(), reset=True, requestKey="reset")
        assert not stage.client("scene.recipe")["edits"].get("things"), "reset left a change"
        routes_pass(stage)

    for name, lamp in RECIPES.items():
        tried(name, lambda name=name, lamp=lamp: recipe(name, lamp))

    for name, inputs in SCENES.items():
        for i, given in enumerate(inputs):
            tried(name, lambda name=name, given=given, i=i: scene(name, given, f"{name}-{i}"))

    def smaller_mesh():
        stage = Stage(engine, folder("model-lod"))
        model = out / "model-lod/project/assets/grid.gltf"
        model.parent.mkdir(exist_ok=True)
        grid(model)
        stage.client("asset.import", path="assets/grid.gltf", id="original", base=stage.head(), author="Fixture",
                     license="Generated geometry", distribute=False, requestKey="import",
                     settings=dict(visual=True, mergeStatic=False, triangles=2500, coarseTriangles=2500))
        wish = dict(id="original", coarseTriangles=400, maxStreamBytes=95000, maxAddedStretch=.05, maxSilhouetteError=.1)
        source = found["model-lod"].read_text()
        answer, changed = stage.run(source, dict(assets=[wish]))
        assert answer and not changed, answer
        answer, changed = stage.run(source, dict(assets=[wish], apply=True))
        assert changed and stage.client("asset.inspect", id="original-startup"), answer

    tried("model-lod", smaller_mesh)

    def motion_index():
        stage = Stage(engine, folder("index-locomotion"))
        actor = robot()
        actor["id"] = "robot"
        actor["settings"].pop("locomotion")
        stage.client("models.prepare", base=stage.head(), requestKey="robot", **actor)
        source = found["index-locomotion"].read_text()
        answer, changed = stage.run(source, dict(source="robot", id="walker"))
        assert changed and stage.client("asset.inspect", id="walker")["asset"]["settings"]["report"]["locomotion"]["samples"], answer
        answer, changed = stage.run(source, dict(source="robot", id="walker"))
        assert answer and not changed, answer

    tried("index-locomotion", motion_index)

    def district():
        source = (PROGRAMS / "lib/district.venom").read_text()
        answer, _ = Stage(engine, folder("district")).run(source, HOLLOW)
        assert len(answer["lots"]) == 2 and answer["svg"].startswith("<svg"), answer

    tried("district", district)

    known = {*LEFT_OUT, *DRAWING, *ON_STAGE, *IN_GAME, *SCENES, "cinema-arch", "model-lod", "index-locomotion"}
    for name in found:
        if name not in known:
            tried(name, lambda name=name: builds(name))

    tried("printed", lambda: check_printed(Stage(engine, folder("printed"))))

    for name in sorted(only - {*found, *RECIPES, "district", "printed"}):
        failed.append(name)
        print("FAILED", name, "no such program")
    print(f"{count} programs ran, {len(LEFT_OUT)} left out" if not only else f"{count} programs ran")
    assert not failed, "failed: " + ", ".join(failed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("names", nargs="*", help="only these, such as cutscene or vfx/rosette")
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "example-programs-") as directory:
        run(options.engine.resolve(), directory, set(options.names))
