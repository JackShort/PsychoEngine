"""Path-traced stills against answers known without them.

The pictures come from the native preview worker through render.capture. Its
report gives the linear light at asked points, before exposure. The room and
the panel's shadow are held against tests/fixtures/path_tracer_reference.mjs,
a separate solver that shares no code with the engine. The rest has answers of
its own: a furnace, a lamp's falloff, metal beside the real-time picture, what
may cast a shadow, a pane, panes that are only part clear, a ball of glass, a
mirror and a skinned pose. Then the noise: how it falls with the samples, whether the
report tells it rightly, and what the filter takes away. Last the controls:
the same picture twice, a noise target, a time limit, cancelling, and the list
of what a picture leaves out.

Needs scripts/native.sh and the engine. Takes about two minutes, and
`--only room noise`, which hold the accuracy and the noise, less than one. Look at the pictures in the output folder too.
"""
import argparse
import json
import math
from pathlib import Path
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, with_libraries  # noqa: E402
from output_switch import png as read_png  # noqa: E402

FIXTURE = root / "tests/fixtures/path-tracer.venom"
SIZE = [480, 270]
# From `node tests/fixtures/path_tracer_reference.mjs 3`, three million paths a
# spot: red, green and blue, up to one scale for the whole room.
ROOM = dict(
    middle=([-.5, 0, 898.8], [.01442, .01294, .01244]), byRed=([-1.8, 0, 898.6], [.01116, .0091, .008696]),
    byGreen=([1.8, 0, 898.9], [.005729, .006831, .005307]), north=([-.6, 2, 898], [.01573, .01425, .01349]),
    northRed=([-1.8, 1.2, 898], [.009759, .007453, .007026]), northGreen=([1.8, 2.4, 898], [.009172, .0103, .008373]),
    red=([-2, 1.5, 899.5], [.01133, .0007659, .0005632]), green=([2, 2.5, 899.5], [.001024, .01014, .0009236]),
    roof=([-1.5, 4, 899], [.006218, .004031, .003479]), shade=([1.4, 0, 898.4], [.006463, .006686, .005566]),
    block=([.7, .8, 899.8], [.006675, .006774, .005713]))
HALF_SHADOW = .004077 / .006713


def camera(eye, target, fov):
    return dict(eye=eye, target=target, fov=fov)


ROOM_VIEW = camera([0, 2, 901.8], [0, 1.9, 898], 80)
PANEL_VIEW = camera([0, 1.6, 206], [0, .4, 200], 50)


def project(view, point):
    """Where a point of the world lands in the picture, 0 to 1."""
    def dot(a, b): return sum(x * y for x, y in zip(a, b))
    def cross(a, b): return [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]]
    def unit(a): return [x / math.sqrt(dot(a, a)) for x in a]
    ahead = unit([a - b for a, b in zip(view["target"], view["eye"])])
    right = unit(cross(ahead, [0, 1, 0]))
    up, to = cross(right, ahead), [a - b for a, b in zip(point, view["eye"])]
    far, tall = dot(to, ahead), math.tan(math.radians(view["fov"]) / 2)
    return [.5 + dot(to, right) / (2 * far * tall * SIZE[0] / SIZE[1]), .5 - dot(to, up) / (2 * far * tall)]


def luma(c):
    return .2126 * c[0] + .7152 * c[1] + .0722 * c[2]


class Studio:
    def __init__(self, engine, out):
        self.out = out
        self.client = c = Client(engine, out / "state")
        folder = out / "project"
        c("project.create", template="blank", id="path-tracer", path=str(folder), requestKey="project")
        c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]
        stock = FIXTURE.with_suffix(".assets")
        for asset in json.loads((stock / "assets.json").read_text()):
            file = asset.pop("file")
            (folder / "assets").mkdir(exist_ok=True)
            shutil.copy(stock / file, folder / "assets" / file)
            c("asset.import", path=str(folder / "assets" / file), base=c("session.attach")["revision"], **asset,
              requestKey="asset/" + asset["id"])
        given = dict(gameplay=with_libraries(FIXTURE.with_suffix(".game.venom")), modules={},
                     data=json.loads(FIXTURE.with_suffix(".data.json").read_text()))
        self.revision = c("script.run", source=with_libraries(FIXTURE), input=given, requestKey="assemble")["result"]["revision"]
        self.shots = 0

    def request(self, view, trace, revision=None):
        self.shots += 1
        asked = dict(revision=revision or self.revision, backend="native", tick=60, resolution=SIZE, camera=view,
                     requestKey=f"shot{self.shots}")
        return dict(asked, pathTrace=trace) if trace else asked

    def take(self, name, view, points=None, revision=None, **trace):
        """The picture's file, and its report with `points` by their names."""
        names = list(points or {})
        if points:
            trace["points"] = [p if len(p) == 2 else project(view, p) for p in points.values()]
        shot = self.client("render.capture", **self.request(view, trace, revision))
        picture = self.out / (name + ".png")
        shutil.copy(self.file(shot["image"]), picture)
        report = shot["pathTrace"][0] if trace else None
        if points:
            report["points"] = dict(zip(names, report["points"]))
        return picture, report

    def file(self, image):
        return next(p for p in self.out.rglob(f"*{image['digest']}*") if p.is_file())

    def light(self, name, view, points, **trace):
        report = self.take(name, view, points, **trace)[1]
        return {k: luma(p["rgb"]) for k, p in report["points"].items()}, report


def near(value, wanted, part, text):
    print(f"  {text}: {value:.5g}, wanted {wanted:.5g}")
    assert abs(value / wanted - 1) <= part, f"{text}: {value}, wanted {wanted} within {part}"


def furnace(s):
    """Nothing white may show in a room of one brightness."""
    spots = dict(wall=[0, 3.3, -4], plain=[-1.8, 2, .5], plainEdge=[-1.8, 2.42, 0], metal=[-.6, 2, .5],
                 metalEdge=[-.6, 2.42, 0], mirror=[.6, 2, .5], glass=[1.8, 2, .5], glassEdge=[1.8, 2.4, 0])
    light, report = s.light("furnace", camera([0, 2, 3.6], [0, 2, 0], 60), spots, samples=256, bounces=32)
    for k, v in light.items():
        near(v / light["wall"], 1, .03, "furnace " + k)
    assert report["notTraced"] == [], report["notTraced"]


def lamps(s):
    """Light falls with h/d^3 on a floor without a highlight under a small lamp. A panel's shadow
    is whole to 0.5 m from the middle and gone at 1 m."""
    view = camera([0, 7, 1000.5], [0, 0, 1000], 60)
    light, _ = s.light("lamp", view, dict(under=[0, 0, 1000], side=[2, 0, 1000], far=[3, 0, 1000]), samples=64, bounces=0)
    for k, x in dict(side=2, far=3).items():
        near(light[k] / light["under"], (2 / math.hypot(2, x))**3, .02, f"falloff at {x} m")
    spots = dict(dark=[.3, 0, 200], half=[.75, 0, 200], lit=[1.15, 0, 200])
    light, _ = s.light("panel", PANEL_VIEW, spots, samples=512, bounces=0)
    assert light["dark"] < .005 * light["lit"], light
    near(light["half"] / light["lit"], HALF_SHADOW, .03, "half shadow of the panel")


def patch(picture, at, size=2):
    """The mean colour around a place in a picture, 0 to 255."""
    width, height, n, rows = read_png(picture)
    x, y = round(at[0] * width), round(at[1] * height)
    spots = [rows[j][i * n:i * n + 3] for j in range(y - size, y + size + 1) for i in range(x - size, x + size + 1)]
    return [round(sum(p[k] for p in spots) / len(spots), 1) for k in range(3)]


def metals(s):
    """A conductor scatters nothing, another metal keeps some matte light, and
    the traced picture agrees with the real-time one about both."""
    view = camera([0, 6, 1104], [0, 0, 1100], 40)
    spots = dict(plain=[-1.6, .05, 1100], conductor=[0, .05, 1100], matte=[1.6, .05, 1100])
    light, report = s.light("metals", view, spots, samples=256, bounces=0)
    print("  light", {k: round(v, 5) for k, v in light.items()})
    assert light["conductor"] < .1 * light["plain"], light
    assert light["plain"] < .5 * light["matte"], light
    traced, live = (s.take(name, view, **t)[0] for name, t in
                    (("metals-traced", dict(samples=256)), ("metals-live", {})))
    for k, p in spots.items():
        a, b = (patch(image, project(view, p)) for image in (traced, live))
        print(f"  {k}: traced {a}, real time {b}")
        assert max(abs(x - y) for x, y in zip(a, b)) < 8, (k, a, b)


def shadows(s):
    """A material that casts no shadow casts none in a traced picture either.
    Glass is the exception: its shadow is light that it lets through, coloured."""
    names = ["none", "solid", "solidFree", "glass", "glassFree", "objectFree"]
    rgb = {}
    for i, name in enumerate(names):
        x = (i - 2.5) * 30
        report = s.take("shade-" + name, camera([x + 5, 1, 1200], [x, 0, 1200], 50), dict(floor=[x, 0, 1200]), samples=64, bounces=0)[1]
        rgb[name] = report["points"]["floor"]["rgb"]
    open_ = rgb["none"]
    share = {k: [a / b for a, b in zip(v, open_)] for k, v in rgb.items()}
    print("  light that arrives", {k: [round(x, 4) for x in v] for k, v in share.items()})
    assert max(share["solid"]) < 1e-3
    for k in ("solidFree", "objectFree"):
        for x in share[k]:
            near(x, 1, .01, k)
    # Two faces reflect 4 percent each, and the rest takes the glass's colour,
    # which the engine stores as its square root.
    for k in ("glass", "glassFree"):
        for x, c in zip(share[k], (0xff, 0x80, 0x40)):
            near(x, .96**2 * min((c / 255)**2, .995)**.43, .01, k)


def glass(s):
    """Each face of a pane of index 1.5 turns 0.04 back, and with what goes
    back and forth inside 0.96/1.04 comes through. A ball turns what is behind
    it round."""
    light, _ = s.light("pane", camera([0, 2, 306], [0, 2, 300], 45), dict(open=[-1.5, 2, 300], through=[1.5, 2, 300]),
                       samples=256, bounces=0)
    near(light["through"] / light["open"], .96 / 1.04, .015, "light through a pane")
    _, report = s.take("ball", camera([0, 2, 407], [0, 2, 400], 28), dict(left=[-.35, 2, 401], right=[.35, 2, 401]), samples=64)
    left, right = (report["points"][k]["rgb"] for k in ("left", "right"))
    assert left[2] > 5 * left[0] and right[0] > 5 * right[2], (left, right)


def panes(s):
    """Glass that holds back 28 percent lets 72 through each pane, less what its
    faces turn back, however the pane is made: a sheet, a slab, and a slab
    whose edges are gone. Two panes let through the square of that, and the
    light on a floor behind them follows the same numbers."""
    names = ["open", "sheet", "slab", "shell", "two"]
    # The engine keeps a weight in 127 steps and the glass's colour a little
    # below white, taken to the power of its depth.
    weight = round(.72 * 127) / 127
    clear = weight * .995**(.18 + (.43 - .18) * weight)
    seen, _ = s.light("panes", camera([0, 2, 1412], [0, 2, 1400], 26), {k: [(i - 2) * 2, 2, 1400] for i, k in enumerate(names)},
                           samples=512, bounces=0)
    one = clear * .96 / 1.04
    # Light goes back and forth between two panes as well.
    back = .04 + .96**2 * .04 * clear**2 / weight
    wanted = dict(sheet=one, slab=one, shell=one, two=one**2 / (1 - back**2))
    for k, v in wanted.items():
        near(seen[k] / seen["open"], v, .015, f"wall behind {k}")
    lit = {}
    for i, name in enumerate(names):
        x = (i - 2.5) * 30
        lit[name] = s.light("panes-floor-" + name, camera([x + 5, 1, 1500], [x, 0, 1500], 50), dict(floor=[x, 0, 1500]),
                            samples=64, bounces=0)[0]["floor"]
    # A shadow ray leaves out what goes back and forth.
    for k, v in dict(sheet=one, slab=clear * .96**2, shell=clear * .96**2, two=(clear * .96**2)**2).items():
        near(lit[k] / lit["open"], v, .01, f"floor behind {k}")


def milky(s):
    """Glass that is only part clear scatters and glows about as in the game,
    which adds a little matte light toward the edge that fully clear glass
    would show too."""
    view = camera([0, 6, 1304], [0, 0, 1300], 40)
    traced, live = (s.take(name, view, **t)[0] for name, t in
                    (("milky-traced", dict(samples=256)), ("milky-live", {})))
    for i, k in enumerate(("tinted", "white", "glowing")):
        a, b = (patch(image, project(view, [(i - 1) * 1.6, .01, 1300])) for image in (traced, live))
        print(f"  {k}: traced {a}, real time {b}")
        assert max(b) > 60 and max(abs(x - y) for x, y in zip(a, b)) < 20, (k, a, b)


def grid(flip=False):
    """Points over the whole picture, or the same ones as a mirror shows them."""
    cells = [((x + .5) / 16, (y + .5) / 8) for y in range(8) for x in range(16)]
    return {i: [1 - u if flip else u, v] for i, (u, v) in enumerate(cells)}


def mirror(s):
    """A mirror against the same things seen from where it shows them: bricks
    with a texture and a ball with a material of the project's own. The
    engine's smoothest reflection still has a width, so edges are softer."""
    shown = s.take("mirror", camera([0, 1.5, 501.2], [0, 1.5, 500], 50), grid(), samples=256, bounces=1)[1]["points"]
    there = s.take("open", camera([0, 1.5, 598.8], [0, 1.5, 600], 50), grid(True), samples=256, bounces=0)[1]["points"]
    a, b = ([luma(p["rgb"]) for p in row.values()] for row in (shown, there))
    mean = sum(b) / len(b)
    error = sum(abs(x - y) for x, y in zip(a, b)) / sum(b)
    contrast = sum(abs(y - mean) for y in b) / sum(b)
    print(f"  mirror: differs by {error:.4f} where the picture itself varies by {contrast:.3f}")
    assert contrast > .4 and error < .08, (error, contrast)


def pose(s):
    """The clip has bent the bar: light where the bend puts it, none where it
    stood upright."""
    view = camera([6, 1.2, 700.5], [0, 1.2, 700.5], 45)
    spots = dict(foot=[0, .5, 700], elbow=[0, 1.1, 700.1], bent=[0, 1.1, 701.2], tip=[0, 1.1, 701.8], upright=[0, 2.4, 700])
    light, _ = s.light("bar", view, spots, samples=64, bounces=0)
    print("  bar:", {k: round(v, 5) for k, v in light.items()})
    assert min(light[k] for k in ("foot", "bent", "tip")) > 20 * light["upright"], light


def room(s):
    """Bounced light and its colour, spot by spot, against the solver."""
    points = {k: at for k, (at, _) in ROOM.items()}
    _, report = s.take("room", ROOM_VIEW, points, samples=512)
    got = {k: p["rgb"] for k, p in report["points"].items()}
    scale = sum(luma(c) for c in got.values()) / sum(luma(c) for _, c in ROOM.values())
    worst = {}
    for k, (_, wanted) in ROOM.items():
        # A red wall returns next to no blue, so all is held against the spot's light.
        worst[k] = max(abs(g / scale - w) for g, w in zip(got[k], wanted)) / luma(wanted)
    print("  room against the solver:", {k: round(v, 4) for k, v in worst.items()})
    assert max(worst.values()) < .05 and sum(worst.values()) / len(worst) < .02, worst


def noise(s):
    """Four times the samples halve the noise or better, the report's own
    figure falls alike and is no smaller than the truth."""
    def spread(a, b):
        rows = [(luma(a[k]["rgb"]) - luma(b[k]["rgb"]), luma(a[k]["rgb"])) for k in a]
        return math.sqrt(sum(d * d for d, _ in rows) / 2 / len(rows)) / (sum(m for _, m in rows) / len(rows))
    counts, true, told, small = (16, 64, 256), [], [], []
    for n in counts:
        a, b = (s.take(f"noise{n}", ROOM_VIEW, grid(), samples=n, seed=seed)[1] for seed in (1, 2))
        true.append(spread(a["points"], b["points"]))
        told.append(a["noise"])
        small.append(math.sqrt(sum(p["error"]**2 for p in a["points"].values()) / 128)
                     / (sum(luma(p["rgb"]) for p in a["points"].values()) / 128))
    slope = {k: math.log(v[-1] / v[0]) / math.log(counts[-1] / counts[0]) for k, v in dict(true=true, told=told).items()}
    print("  noise: true", [round(v, 5) for v in true], "told for the points", [round(v, 5) for v in small],
          "told for the picture", [round(v, 5) for v in told], "slopes", {k: round(v, 3) for k, v in slope.items()})
    assert all(-1 < v < -.42 for v in slope.values()), slope
    # Well spread samples err less than their own scatter says, never much more.
    assert all(.3 < t / m < 1.4 for t, m in zip(true, small)), (true, small)


def controls(s):
    same = [s.take(f"same{i}", PANEL_VIEW, samples=24, bounces=4)[0].read_bytes() for i in range(2)]
    other = s.take("seed", PANEL_VIEW, samples=24, bounces=4, seed=1)[0].read_bytes()
    assert same[0] == same[1] and other != same[0], "the same settings give the same picture, another seed another"
    spots = dict(half=[.75, 0, 200], lit=[1.15, 0, 200])
    plain, _ = s.light("plain", PANEL_VIEW, spots, samples=64)
    filtered, report = s.light("filtered", PANEL_VIEW, spots, samples=64, denoise=True)
    assert report["denoised"] is True and report["denoiseMs"] > 0
    # Points tell the samples' own light, with or without the filter.
    assert filtered == plain
    _, report = s.take("target", PANEL_VIEW, samples=4096, bounces=2, noise=.03)
    print("  noise target:", report["samples"], "samples", report["noise"])
    assert report["done"] == "noise" and report["noise"] <= .03 and report["samples"] < 4096
    _, report = s.take("limit", PANEL_VIEW, samples=65536, bounces=2, timeLimit=1)
    print("  time limit:", report["samples"], "samples in", round(report["traceMs"]), "ms")
    assert report["done"] == "time" and 1000 <= report["traceMs"] < 8000
    bright, _ = s.light("unclamped", PANEL_VIEW, spots, samples=24, bounces=4)
    dark, report = s.light("clamped", PANEL_VIEW, spots, samples=24, bounces=4, clamp=.001)
    assert abs(report["clamp"] - .001) < 1e-6 and dark["lit"] < bright["lit"]


def cancel(s):
    """A cancelled job stops soon and the worker takes the next picture."""
    c = s.client
    job = c("render.capture", background=True, **s.request(ROOM_VIEW, dict(samples=65536)))["id"]
    seen, until = None, time.monotonic() + 60
    while time.monotonic() < until and not seen:
        time.sleep(.25)
        state = c("job.status", job=job)
        assert state["state"] in ("queued", "running"), state
        seen = "trace" in json.dumps(state.get("progress", ""))
    assert seen, "the job never told how far it was"
    started = time.monotonic()
    c("job.cancel", job=job, requestKey="cancel")
    s.take("after", PANEL_VIEW, samples=1)
    took = time.monotonic() - started
    print(f"  cancelled, and the next picture was there after {took:.1f} s")
    assert took < 15 and c("job.status", job=job)["state"] == "cancelled"


def gaps(s):
    """What a picture leaves out has a name in its report."""
    mist = dict(op="create", id="steam", at=[0, 1, 200], components=dict(Emitter=dict(kind="mist", rate=40, color="#678baa")))
    edit = s.client("scene.patch", base=s.revision, ops=[mist], requestKey="steam")
    _, report = s.take("gaps", PANEL_VIEW, revision=edit["revision"], samples=4)
    assert [g["feature"] for g in report["notTraced"]] == ["particles"] and all(g["instead"] for g in report["notTraced"]), report["notTraced"]
    try:
        s.take("bad", PANEL_VIEW, samples=0)
    except RuntimeError as e:
        assert "samples" in str(e)
    else:
        raise AssertionError("no samples were accepted")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--only", nargs="*", help="names of the checks to run")
    args = parser.parse_args()
    out = args.out or Path(tempfile.mkdtemp(prefix="path-tracer-"))
    out.mkdir(parents=True, exist_ok=True)
    print("Pictures in", out)
    s = Studio(args.engine.resolve(), out.resolve())
    try:
        for check in (furnace, lamps, metals, shadows, glass, panes, milky, mirror, pose, room, noise, controls, cancel, gaps):
            if args.only and check.__name__ not in args.only:
                continue
            began = time.monotonic()
            print(check.__name__)
            check(s)
            print(f"  {time.monotonic() - began:.1f} s", flush=True)
    finally:
        s.client("session.close", requestKey="close")
    print("path tracer passed")


if __name__ == "__main__":
    main()
