"""Run the small example of every plugin, repeat it in the exported player and look at what it draws.

Each plugins/<id>/examples/use.venom must finish. The exported WebAssembly player must then reach the same digest,
also after a seek and a restore. The picture of a plugin that draws must differ from the same scene without it,
the mesh and the flipbook of an effect must show. A still must show how far a detailed fire has burned and where
the wind has blown a flag.
    python3 tests/plugins/plugin_packages.py [ID...] [--no-pictures]
"""
from argparse import ArgumentParser
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace

from engine_fixture import Project, ROOT

sys.path.insert(0, str(ROOT/"tests/e2e"))
from first_use import flag  # noqa: E402

# The particle plugin has no use.venom. Its examples are tools for effects, so this one puts a preset into the scene.
GAME = """@derive(std.Json)
pub struct State { pub fire: u32 = 0u32 }
@derive(std.Json)
struct Play { request: u32, position: [f32; 3] }
@derive(std.Json)
struct Answer { handle: u32 = 0u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.tick == 1u32 { f.plugin("vfx").call(mut f, "fire", "playSet", Play { request: 1u32, position: [0.0f32, 0.0f32, 0.0f32] }) }
    if f.result<Answer>("fire") is .Some(a) { s.fire = a.handle }
}
"""
VFX = """@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r##"%s"##)
}
""" % json.dumps({
    "calls": [
        {"op": "vfx.configure", "args": {"base": "$revision", "value": {"preset": "campfire"}, "requestKey": "$task/fire"}},
        {"op": "scene.patch", "args": {"base": "$revision", "requestKey": "$task/look", "ops": [
            {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
            {"op": "set", "entity": "camera", "component": "Transform", "field": "translation", "value": [0, 1.2, 4]},
            {"op": "set", "entity": "camera", "component": "Camera", "field": "target", "value": [0, 0.7, 0]},
            {"op": "game.set", "field": "rules", "value": "game"},
            {"op": "script.set", "id": "game", "source": GAME},
        ]}},
    ],
    "return": {"revision": "$revision", "tick": 90},
}, separators=(",", ":"))
# Makes the calls of a fluid plan on the first tick.
PLANNED = """@derive(std.Json)
pub struct State {}

pub fn step(mut _s: State, mut f: pe.Frame) {
    if f.tick != 1u32 { return }
    let plan = std.json.Value.parse(r##"CALLS"##) catch { _ => return }
    let .List { items: calls } = plan else { return }
    for i in 0u64..calls.len() {
        let .Some(.Str { value: method }) = calls[i].get_view("method") else { continue }
        let .Some(args) = calls[i].get_view("args") else { continue }
        f.plugin("fluids").call(mut f, "call${i}", method, args.to_owned())
    }
}
"""
# Where the mesh and the flipbook of plugins/vfx/examples/graphics.venom appear, as [x, y, width, height].
PLACES = {"mesh": [180, 120, 118, 120], "flipbook": [342, 120, 118, 120]}
# What these leave in the picture is large enough to measure: the least share of changed pixels.
# The sheets of the cloth plugin are not drawn yet, but live cloth is, see GROWN.
DRAWN = {"atmosphere": .005, "fluids": .04, "ocean": .3, "vegetation": .003, "vfx": .008}
# The same between two stills of a fire or of a flag, one at the start.
GROWN = {"fluids": .05, "cloth": .02}
CLEAR = {"ocean": "water.clear"}
# A plot keeps the plugin at work without its settings.
PLOTS = {"vegetation": ["oak"]}


def examples():
    found = {path.parents[1].name: path.read_text() for path in sorted(ROOT.glob("plugins/*/examples/use.venom"))}
    return dict(found, vfx=VFX)


def play(project, source):
    call = project.call
    made = call("script.run", source=source, requestKey="use")["result"]
    run = call("run.start", revision=made["revision"], requestKey="again")["run"]
    status = call("run.step", run=run, expectedTick=0, ticks=made["tick"], requestKey="steps")
    assert status["tick"] == made["tick"] and not status.get("error"), status
    base = project.export(made["revision"])
    record = project.temp/"recording.json"
    record.write_text(json.dumps(call("run.recording", run=run)["recording"]))
    return made, project.node("plugin_packages.mjs", base, record)


def built(project, revision, key):
    """The browser draws finished builds only."""
    ready = project.wait_job(project.call("build.create", revision=revision, requestKey=key + "/build")["id"])
    assert ready["state"] == "succeeded", ready
    return revision


def look(project, name, made, digest):
    call = project.call
    shots = []
    for step in ("with", "without"):
        shot = call("render.capture", revision=made["revision"], tick=made["tick"], backend="browser",
                    resolution=[640, 360], requestKey=step)
        shots.append(shot["image"]["id"])
        if step == "with":
            assert shot["digest"] == digest, "the picture shows another game than the run"
            cleared = call(CLEAR.get(name, name + ".clear"), base=made["revision"], requestKey="clear")
            ops = [{"op": "script.set", "id": "game", "source": "@deterministic\npub fn step(state: str, _input: str) -> Result<str, str> { .Ok(state.clone()) }"}]
            ops += [{"op": "remove", "entity": id} for id in PLOTS.get(name, [])]
            empty = call("scene.patch", base=cleared["revision"], ops=ops, requestKey="empty")["revision"]
            # The build of the full game is still there, and must not stand in for this one
            call("render.capture", reject="has none", revision=empty, tick=made["tick"], backend="browser",
                 resolution=[640, 360], requestKey="unbuilt")
            made = dict(made, revision=built(project, empty, "empty"))
    seen = call("view.compare", left=shots[0], right=shots[1], threshold=6)["difference"]
    assert seen["fraction"] >= DRAWN[name], (name, seen["fraction"])
    return seen["fraction"]


def pictures(project):
    """The mesh and the flipbook that an effect brings along must show in its picture."""
    call = project.call
    source = (ROOT/"plugins/vfx/examples/graphics.venom").read_text()
    effect = call("script.run", source=source, requestKey="effect")["result"]["effect"]
    plain = {key: value for key, value in effect.items() if key != "graphics"}
    base = call("script.run", source=VFX.replace("1.2,4]", "1,4]").replace("0,0.7,0]", "0,1,0]"),
                requestKey="stage")["result"]["revision"]
    shots = []
    for step, value in [("own", effect), ("plain", plain)]:
        base = call("vfx.configure", base=base, value={"effect": value}, requestKey=step)["revision"]
        shots.append(call("render.capture", revision=built(project, base, step), tick=45, backend="browser", resolution=[640, 360],
                          requestKey=step + "/shot")["image"]["id"])
    seen = {}
    for name, region in PLACES.items():
        difference = call("view.compare", left=shots[0], right=shots[1], region=region, threshold=6)["difference"]
        seen[name] = difference["fraction"]
        assert seen[name] >= .1, (name, difference)
    return seen


def burning(project):
    """A detailed fire, whose flames only the graphics card has."""
    call = project.call
    base = call("fluids.configure", base=call("session.attach")["revision"], value={}, requestKey="plugin")["revision"]
    plan = call("fluids.compile", preset="campfire")["plan"]
    ops = [dict(op="terrain.configure", value=dict(form="flat", water="dry")),
           dict(op="set", entity="camera", component="Transform", field="translation", value=[0, 1.5, 5]),
           dict(op="set", entity="camera", component="Camera", field="target", value=[0, 1.2, 0]),
           dict(op="game.set", field="rules", value="game"),
           dict(op="script.set", id="game", source=PLANNED.replace("CALLS", json.dumps(plan["calls"])))]
    return call("scene.patch", base=base, ops=ops, requestKey="look")["revision"]


def flying(project):
    """A flag of live cloth in the wind."""
    (project.root/"assets").mkdir(exist_ok=True)
    flag(project.root/"assets/flag.glb")
    base = project.call("asset.import", base=project.call("session.attach")["revision"], id="flag", path="assets/flag.glb",
                        author="Engine test", license="Original generated fixture", distribute=True, requestKey="flag",
                        settings=dict(visual=True, liveCloth=dict(wind=[1.5, 0, -3])))["revision"]
    ops = [dict(op="terrain.configure", value=dict(form="flat", water="dry")),
           dict(op="set", entity="camera", component="Transform", field="translation", value=[-3, 2, 5]),
           dict(op="set", entity="camera", component="Camera", field="target", value=[-3, 2, 0]),
           dict(op="create", id="flag", at=[0, 0, 0], components=dict(Visual=dict(kind="model", asset="flag")))]
    return project.call("scene.patch", base=base, ops=ops, requestKey="scene")["revision"]


def grown(project, name, revision):
    """A still shows what has become of it until its tick, or says that it does not."""
    seen = {}
    built(project, revision, "grown")
    for backend in ("browser", "native"):
        shots = [project.call("render.capture", revision=revision, tick=tick, backend=backend, resolution=[640, 360],
                              requestKey=f"{backend}/{tick}") for tick in (3, 120)]
        told = [note["kind"] for note in shots[1].get("notices") or []]
        change = project.call("view.compare", left=shots[0]["image"]["id"], right=shots[1]["image"]["id"], threshold=6)["difference"]["fraction"]
        assert change >= GROWN[name] or {"cloth_stiff", "past_left_out"} & set(told), (name, backend, change, told)
        seen[backend] = f"{change:.1%} of a {backend} still changes with its tick" + (f" ({', '.join(told)})" if told else "")
    return seen


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("only", nargs="*", metavar="ID")
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    parser.add_argument("--no-pictures", action="store_true")
    options = parser.parse_args()
    names = options.only or sorted(examples())
    for name in names:
        with tempfile.TemporaryDirectory(dir=ROOT/"target", prefix="plugin-") as folder:
            args = SimpleNamespace(engine=options.engine, client=None, trace=Path())
            project = Project(args, Path(folder))
            made, digest = play(project, examples()[name])
            drawn = f", {look(project, name, made, digest):.1%} of the picture" if name in DRAWN and not options.no_pictures else ""
            print(f"{name}: tick {made['tick']}, {digest}{drawn}", flush=True)
        if name in GROWN and not options.no_pictures:
            with tempfile.TemporaryDirectory(dir=ROOT/"target", prefix="plugin-") as folder:
                project = Project(args, Path(folder))
                seen = grown(project, name, dict(fluids=burning, cloth=flying)[name](project))
                print(f"{name}:", ", ".join(seen.values()), flush=True)
        if name == "vfx" and not options.no_pictures:
            with tempfile.TemporaryDirectory(dir=ROOT/"target", prefix="plugin-") as folder:
                seen = pictures(Project(args, Path(folder)))
                print("vfx:", ", ".join(f"{part} {share:.0%} of its place" for part, share in seen.items()), flush=True)
