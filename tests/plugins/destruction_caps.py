"""ER-185. Fracture an open wall and compare the cooked mesh, hulls and 600 ticks to Rust."""
import hashlib
import json
import math

from engine_fixture import fixture


def wall():
    """A closed shell with three windows and shared vertices along each edge."""
    cells = {(i, j) for i in range(7) for j in range(3) if i % 2 == 0 or j % 2 == 0}
    vertices = {}
    faces = []

    def vertex(i, j, z):
        return vertices.setdefault((i * 2, j * 2, z * 7), len(vertices) + 1)

    def quad(a, b, c, d):
        faces.extend([(b, c, d), (b, d, a)])

    for i, j in sorted(cells):
        points = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)]
        a, b, c, d = [vertex(x, y, 0) for x, y in points]
        quad(a, d, c, b)
        e, f, g, h = [vertex(x, y, 1) for x, y in points]
        quad(e, f, g, h)
        for (di, dj), rim in [((0, -1), (a, b, f, e)), ((1, 0), (b, c, g, f)),
                              ((0, 1), (c, d, h, g)), ((-1, 0), (d, a, e, h))]:
            if (i + di, j + dj) not in cells:
                quad(*rim)
    return ("".join("v %d %d %d\n" % v for v in vertices) +
            "".join("f %d %d %d\n" % f for f in faces))


VENOM = """
@derive(std.Json)
pub struct State {
    pub seen: u32 = 0u32
    pub marks: Vec<str> = []
    pub centres: Vec<[f32;3]> = []
    pub standing: u32 = 0u32
    pub moving: u32 = 0u32
}
@derive(std.Json)
struct Target { target: str }
@derive(std.Json)
struct Blast { target: str, point: [f32; 3], radius: f32, damage: f32 }
@derive(std.Json)
struct Condition { standing: u32, moving: u32 }
@derive(std.Json)
struct Page { after: u32 }
@derive(std.Json)
struct Notices { through: u32, count: u32, tick: Vec<u32>, kind: Vec<str>, point: Vec<[f32;3]> }
pub fn step(mut s: State, mut f: pe.Frame) {
    let stone = f.plugin("destruction")
    let target = Target { target: "wall11" }
    if f.tick == 2u32 {
        stone.call(mut f, "blast", "strike", Blast {
            target: "wall11", point: [4.0f32,12.0f32,4.0f32], radius: 18.0f32, damage: 10000.0f32
        })
    }
    if f.tick == 4u32 { stone.call(mut f, "fall", "collapse", target) }
    if stone.query<Page, Notices>(mut f, "breaks", Page { after: s.seen }) is .Some(news) {
        for i in 0u64..news.count.to_u64() {
            s.marks.push("${news.tick[i]}-${news.kind[i]}")
            s.centres.push(news.point[i])
        }
        s.seen = news.through
    }
    if stone.query<Target, Condition>(mut f, "condition", target) is .Some(status) {
        s.standing = status.standing
        s.moving = status.moving
    }
}
"""

def setup(p):
    name = "wall11"
    rev = p.call("session.attach")["revision"]
    file = p.root / "assets/in/wall11.obj"
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(wall())
    rev = p.call("asset.import", id=name, path=str(file.relative_to(p.root)), base=rev,
                 requestKey="import", author="Author", license="CC0-1.0", distribute=True)["revision"]
    view = dict(kind="model", asset=name, size=[1, 1, 1])
    body = dict(kind="static", shape=dict(type="box", halfExtents=[7, 3, 3.5]))
    rev = p.call("scene.patch", base=rev, requestKey="show", ops=[
        dict(op="create", id=name, at=[0, 10, 0], components=dict(Visual=view, Body=body)),
        dict(op="terrain.configure", value=dict(form="flat", elevation=0, water="dry")),
        dict(op="game.set", field="rules", value="game"),
        dict(op="game.set", field="play", value=dict(sdk=dict(version=1), controls=dict(move=True))),
    ])["revision"]
    pattern = dict(type="planar", planes=[dict(normal=[0, 0, 1], point=[7, 3, 2.8]),
                                          dict(normal=[0.15, 0, 1], point=[7, 3, 5.25])])
    cut = p.call("destruction.breakable", asset=name, into=name+".broken", health=500, base=rev,
                 requestKey="break", recipe=dict(size=[2.5] * 3, rubble=0, pattern=pattern))
    assert cut["details"]["report"]["pieces"] == 3
    assert cut["details"]["entities"] == [name]
    a = p.call("asset.inspect", id=name+".broken")["asset"]
    # Imported through the Rust CLI at b1298fd6d using this same OBJ.
    assert a["digest"] == "843b23216c804f3d46a04152e6740cac2f49a74a3b2e06c89bfb58cdce68a21f", a["digest"]
    table = json.dumps(a["settings"]["breakable"], sort_keys=True, separators=(",", ":")).encode()
    assert hashlib.sha256(table).hexdigest() == "186892007ab199d0339be66830634542bf2bdd5c6ad307ea8e21c03fce6ca26c"
    print("Freshly imported wall, oblique cuts, hulls and join weights match Rust.")
    return p.call("scene.patch", base=cut["revision"], requestKey="play",
                  ops=[dict(op="script.set", id="game", source=VENOM)])["revision"]


def play(p, rev):
    run = p.call("run.start", revision=rev, seed=431, seat=0, requestKey="playtest")["run"]
    previous = 0
    ledger = {}
    for step in [3, 8, 60, 96, 180, 300, 420, 600]:
        obs = p.call("run.step", run=run, expectedTick=previous, ticks=step-previous, requestKey=f"step{step}")
        assert obs["tick"] == step and not obs.get("error"), obs
        previous = step
        ledger[step] = p.call("play.inspect", run=run)["state"]
    return ledger


EXPECTED = ['2-crumble', '2-loose', '2-loose', '3-collapse', '92-land', '97-land', '97-crumble', '109-land', '109-crumble']
POINTS = [
    [7, 13, 1.39999998],
    [7, 13, 5.5999999],
    [7, 13, 4.55000019],
    [0, 10, 0],
    [3.63661289, 0.00257683, 11.84411716],
    [14.75540161, 0.00244904, 17.4365921],
    [9.67644787, 4.82170391, 16.22303009],
    [16.00598907, -0.00767231, 8.70597172],
    [9.60905743, 2.81231689, 10.39327335],
]

if __name__ == "__main__":
    with fixture("fracture-cap") as (project, _):
        checks = play(project, setup(project))
        assert checks[3]["moving"] == 2
        assert checks[96]["marks"] == EXPECTED[:5]
        assert checks[180] == checks[300] == checks[420] == checks[600]
        last = checks[600]
        assert last["standing"] == last["moving"] == 0
        assert last["seen"] == len(last["centres"]) == len(EXPECTED)
        assert last["marks"] == EXPECTED, last
        for got, want in zip(last["centres"], POINTS):
            assert math.dist(got, want) < 1e-5, (got, want)
        print("Matched 600 ticks and all three landing times and locations.")
