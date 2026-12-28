"""Detailed smoke and fire of the fluids plugin in a path-traced picture.

A column of pale smoke in the sun is drawn by the real-time renderer and
traced, each with and without the smoke: it must cover what is behind it and
shade the ground alike in both. A campfire at dusk must shine in a traced clip.
Neither may be named as left out, and nor may the water of a burst pipe, whose
surface must be among the triangles.

Needs scripts/native.sh and the engine. Look at the pictures in the output
folder too.
"""
import argparse
import json
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, with_libraries  # noqa: E402
from output_switch import png as read_png  # noqa: E402

FLUIDS = root / "plugins/fluids"
SIZE = [640, 360]
FIRE = dict(eye=[1.9, 1.25, 3], target=[0, .85, 0], fov=44)
SMOKE = dict(eye=[3.6, 2.6, 6.4], target=[-.4, 1.2, 0], fov=44)
PLUME_GAME = """@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let cs = std.json.Cursor.new(state)
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let on = cs.bool_or("on", true) catch { _ => true }
    if tick == 1u64 && on {
        let buf = std.bytes.Bytes.with_capacity(512u64)
        buf.push_str("{\\"state\\":${state},\\"pluginCommands\\":[")
        let i = 0u64
        let it = cs.field("calls") catch { _ => std.json.Cursor.new("[]") }
        while (it.next_elem() catch { _ => .None }) is .Some(c) {
            let meth = c.str_or("method", "") catch { _ => "" }
            let args_raw = std.text.from_utf8_lossy(c.field("args").raw() catch { _ => "{}" })
            if i > 0u64 { buf.push_str(",") }
            buf.push_str("{\\"plugin\\":\\"fluids\\",\\"method\\":\\"${meth}\\",\\"key\\":\\"init${i}\\",\\"args\\":${args_raw}}")
            i += 1u64
        }
        buf.push_str("]}")
        return .Ok(buf.into_str_lossy())
    }
    .Ok("{\\"state\\":${state}}")
}
"""
PLUME = (
    "@deterministic\n"
    "pub fn run(_s: str, _i: str) -> Result<str, str> {\n"
    "    .Ok(r##\""
    + json.dumps(
        {
            "calls": [
                {"op": "fluids.compile", "args": {"source": "$input.source"}},
                {"op": "fluids.configure", "args": {"base": "$revision", "value": {}, "requestKey": "$task/plugin"}},
                {
                    "op": "scene.patch",
                    "args": {
                        "base": "$revision",
                        "requestKey": "$task/scene",
                        "ops": [
                            {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                            {"op": "game.set", "field": "environment", "value": {"sun": [0.7, 0.75, 0.1], "clouds": 0, "fog": 0, "vegetation": 0}},
                            {"op": "game.set", "field": "play", "value": {"sdk": {"version": 1}, "state": {"on": "$input.on", "calls": "$calls.0.plan.calls"}}},
                            {"op": "create", "id": "slab", "components": {"Transform": {"translation": [0, 0.02, 0]}, "Visual": {"kind": "box", "size": [9, 0.04, 7], "color": "#b9b4a8"}}},
                            {"op": "create", "id": "post", "components": {"Transform": {"translation": [-1.7, 0.6, -1.2]}, "Visual": {"kind": "box", "size": [0.4, 1.2, 0.4], "color": "#a8402c"}}},
                            {"op": "game.set", "field": "rules", "value": "game"},
                            {"op": "script.set", "id": "game", "source": PLUME_GAME},
                        ],
                    },
                },
            ],
            "return": {"revision": "$revision"},
        },
        separators=(",", ":"),
    )
    + "\"##)\n}\n"
)


class Studio:
    def __init__(self, engine, out, name, code, given):
        self.out, self.count = out, 0
        self.client = c = Client(engine, out / ("state-" + name))
        folder = out / ("project-" + name)
        c("project.create", template="blank", id=name, path=str(folder), requestKey="project")
        c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]
        self.revision = c("script.run", source=code, input=given, requestKey="assemble")["result"]["revision"]

    def shot(self, name, view, tick, trace=None):
        self.count += 1
        more = dict(pathTrace=trace) if trace else {}
        got = self.client("render.capture", revision=self.revision, backend="native", tick=tick, resolution=SIZE,
                          camera=view, requestKey=f"shot{self.count}", **more)
        file = next(p for p in self.out.rglob(f"*{got['image']['digest']}*") if p.is_file())
        shutil.copy(file, self.out / (name + ".png"))
        told = got["pathTrace"][0] if trace else None
        if told:
            print(name, {k: told.get(k) for k in ("samples", "traceMs", "notTraced")})
        return Picture(self.out / (name + ".png")), told


class Picture:
    def __init__(self, path):
        width, height, self.n, self.rows = read_png(path)
        assert [width, height] == SIZE

    def light(self, left, top, right, bottom):
        """The mean light of a part of the picture, given from 0 to 1."""
        out = [0, 0, 0]
        across = range(int(left * SIZE[0]), int(right * SIZE[0]))
        down = range(int(top * SIZE[1]), int(bottom * SIZE[1]))
        for y in down:
            for x in across:
                for i in range(3):
                    out[i] += (self.rows[y][x * self.n + i] / 255)**2.2 / (len(across) * len(down))
        return out


def study(engine, out, name):
    code = with_libraries(FLUIDS / "examples/study.venom")
    game = with_libraries(FLUIDS / "examples/study.game.venom")
    return Studio(engine, out, name, code, dict(gameplay=game, modules={}, data=dict(name=name)))


def burst(engine, out):
    s = study(engine, out, "burst")
    try:
        told = s.shot("burst-traced", dict(eye=[1.9, 2.3, 3], target=[-.3, .6, -.1], fov=50), 60, dict(samples=64, bounces=12))[1]
    finally:
        s.client("session.close", requestKey="close")
    print("burst", told["pluginTriangles"], "triangles of water")
    assert told["pluginTriangles"] > 5000 and not any("fluids" in row["feature"] for row in told["notTraced"]), told


def campfire(engine, out):
    s = study(engine, out, "campfire")
    try:
        # The detailed grid only runs from one drawn frame to the next, so a
        # fire needs a clip to grow.
        got = s.client("render.capture", revision=s.revision, backend="native", tick=60, frames=30, fps=30, resolution=[320, 180],
                       camera=FIRE, pathTrace=dict(samples=16, bounces=4, points=[[.5, .65], [.3, .3], [.5, .95]]), requestKey="clip")
        shutil.copy(got["videoPath"], out / "campfire-traced.webm")
    finally:
        s.client("session.close", requestKey="close")
    frames = got["pathTrace"]
    assert len(frames) == 30, len(frames)
    for frame in frames:
        assert frame["samples"] == 16 and len(frame["points"]) == 3 and not frame["notTraced"], frame
    # The plume rises through the probe then recedes. Replaying a single
    # volume at every frame would still pass a last-frame color check.
    radiance = [frame["points"][0]["rgb"][0] for frame in frames]
    assert max(radiance[1:-1]) > 1.25 * max(radiance[0], radiance[-1]), radiance
    told = frames[-1]
    flame, sky, ground = (p["rgb"] for p in told["points"])
    print("campfire", dict(flame=flame, sky=sky, ground=ground, notTraced=told["notTraced"]))
    assert not told["notTraced"], told["notTraced"]
    assert flame[0] > 2 * flame[1] > 4 * flame[2] and flame[0] > 20 * max(sky + ground), "no fire in the traced picture"


def plume(engine, out):
    recipe = json.loads((FLUIDS / "src/data/presets/campfire.json").read_text())
    recipe["name"] = "plume"
    region = recipe["regions"][0]
    region.update(id="plume", material="smoke")
    region.pop("radiator")
    region["response"].update(emission=0, tint=[.9, .9, .9], scattering=1, extinction=12)
    region["detail"].update(fuelRatio=0, turbulence=3)
    region["emitters"][0].update(concentration=1)
    shots = {}
    for on in (True, False):
        s = Studio(engine, out, "plume" if on else "clear", PLUME, dict(source=recipe, on=on))
        name = "plume" if on else "clear"
        try:
            for trace in (None, dict(samples=256, bounces=6)):
                shots[on, bool(trace)], told = s.shot(f"{name}-{'traced' if trace else 'drawn'}", SMOKE, 240, trace)
            assert not told["notTraced"], told["notTraced"]
        finally:
            s.client("session.close", requestKey="close")
    for what, spot in dict(smoke=(.53, .22, .56, .5), shade=(.44, .63, .52, .67)).items():
        kept = {}
        for traced in (False, True):
            on, off = (sum(shots[k, traced].light(*spot)) for k in (True, False))
            kept[traced] = on / off
        print(f"  {what}: {kept[False]:.3f} of the light drawn, {kept[True]:.3f} traced")
        assert what == "smoke" or max(kept.values()) < .9, f"no shade: {kept}"
        assert abs(kept[True] / kept[False] - 1) < .25, f"{what} differs: {kept}"
    # Pale smoke hides the green behind it.
    hue = [(lambda c: c[1] / c[2])(shots[on, True].light(.53, .4, .56, .5)) for on in (True, False)]
    print(f"  green over blue behind the smoke: {hue[0]:.2f}, without it {hue[1]:.2f}")
    assert hue[0] < .7 * hue[1], "the traced smoke hides nothing"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or Path(tempfile.mkdtemp(prefix="path-tracer-smoke-"))
    out.mkdir(parents=True, exist_ok=True)
    print("Pictures in", out)
    plume(args.engine.resolve(), out.resolve())
    campfire(args.engine.resolve(), out.resolve())
    burst(args.engine.resolve(), out.resolve())
    print("path-traced smoke passed")


if __name__ == "__main__":
    main()
