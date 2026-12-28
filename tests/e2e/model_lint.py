"""Run the scene.lint fixtures through a real project and read-only run.

These are the distances, areas, support cases, shadow tests, collider mismatches
and baseline transitions used by the Rust modeler's scene checks.
"""
import argparse
import json
from pathlib import Path

from model_authoring import Client, picture, refused, root, workplace


def create(name, at, **parts):
    return dict(op="create", id=name, components=dict(Transform=dict(translation=at), **parts))


def box(name, size, at, body=None, kind="box", half=None):
    if isinstance(size, (int, float)):
        size = [size] * 3
    parts = dict(Visual=dict(kind=kind, size=size, color="#808080"))
    if body:
        parts["Body"] = dict(kind=body, shape=dict(type="box", halfExtents=half or [v / 2 for v in size]))
    return create(name, at, **parts)


def light(name, at, direction=None, **settings):
    lamp = dict(color="#fff5e0", lumens=200, radius=3)
    if direction:
        lamp["spot"] = dict(direction=direction, inner=20, outer=40)
    return create(name, at, Light={**lamp, **settings})


def shift(name, point):
    return dict(op="set", entity=name, component="Transform", field="translation", value=point)


TABLE = box("table", [2, 0.8, 1], [0, 0.4, 0], "static")


class Lab:
    def __init__(self, out, engine, name, *ops):
        self.folder = out / name
        self.client = client = Client(engine, out / f"{name}-state")
        client("project.create", id=name, template="blank", path=str(self.folder), requestKey="create")
        client.session = client("session.open", project=str(self.folder), branch="main", requestKey="open")["session"]
        self.patch("add", TABLE, *ops)

    def head(self):
        return self.client("session.attach")["revision"]

    def patch(self, name, *ops):
        self.client("scene.patch", base=self.head(), ops=list(ops), requestKey=name)

    def lint(self, name, **options):
        result = self.client("scene.lint", **options)
        out = self.folder.parent / f"{self.folder.name}-{name}.json"
        out.write_text(json.dumps(result, indent=2))
        return result


def faults(out, engine):
    lab = Lab(out, engine, "faults",
              box("crate", 0.4, [0.5, 0.97, 0], "dynamic"),
              box("cup", [0.08, 0.1, 0.08], [-0.5, 0.87, 0]),
              box("coin", [0.02, 0.01, 0.02], [0, 0.4, 0]),
              box("poster", [0.6, 0.4, 0.02], [0, 0.4, -0.49]),
              box("lost", 0.5, [6, -1, 0]))
    head = lab.head()
    report = lab.lint("all")
    assert report["revision"] == head and report["things"] == 6
    assert not report["ok"] and len(report["issues"]) == 5 and "previews" not in report, report
    issues = {f["kind"]: f for f in report["issues"]}
    assert list(issues) == ["inside", "floats", "buried", "flicker", "hidden"]
    for f in issues.values():
        assert f["severity"] == "warning" and f["hint"] and f["message"] and len(f["at"]) == 3
    assert (issues["inside"]["target"], issues["inside"]["with"]) == ("crate", "table")
    assert abs(issues["inside"]["mm"] - 30) < 1
    assert issues["floats"]["target"] == "cup" and abs(issues["floats"]["mm"] - 20) < 1
    assert issues["buried"]["target"] == "lost" and issues["hidden"]["target"] == "coin"
    assert abs(issues["flicker"]["cm2"] - 2400) < 1
    viewed = lab.lint("sheet", pictures=True)
    n, rows = picture(viewed, (842, 1264))
    red = sum(row[i] > max(60, 2 * row[i + 2]) for row in rows for i in range(0, len(row), n))
    blue = sum(row[i + 2] > max(60, 1.3 * row[i]) for row in rows for i in range(0, len(row), n))
    assert red > 1000 and blue > 1000, (red, blue)
    assert lab.lint("floats", kinds=["floats"])["issues"] == [issues["floats"]]
    assert "inside" not in lab.lint("allow", allow=[["cra*", "table"]])["counts"]
    assert len(lab.lint("short", limit=2)["issues"]) == 2
    refused(lambda: lab.lint("kind", kinds=["odd"]), "moving, inside")
    refused(lambda: lab.lint("escape", save="../base"), "letters")
    refused(lambda: lab.lint("ticks", ticks=[0, 5]), "run")
    refused(lambda: lab.lint("near", near=20), "run")
    assert lab.head() == head
    print("millimetres, cm², pair pictures, filters and refusals passed")


def support(out, engine):
    lab = Lab(out, engine, "support",
              box("crate", 0.4, [0.5, 1, 0], "dynamic"),
              box("cup", [0.08, 0.1, 0.08], [-0.5, 0.85, 0]),
              box("post", [0.1, 1.2, 0.1], [3, 0.4, 0], "static"),
              box("rail", [1.5, 0.08, 0.05], [3.75, 0.8, 0], "static"),
              box("wall", [4, 3, 0.2], [0, 1.5, 3], "static"),
              box("window", [1, 1, 0.04], [0, 1.5, 2.87]),
              box("ball", 0.2, [-3, 2, 0], "dynamic", "sphere"))
    report = lab.lint("right", save="right")
    assert report["ok"] and report["issues"] == [] and report["counts"] == {"built": 1}, report
    built = lab.lint("built", kinds=["built"])
    assert built["ok"] and len(built["issues"]) == 1 and built["issues"][0]["severity"] == "info"
    later = lab.lint("changed", against="right", kinds=["built"])["against"]
    assert later["new"] == 0 and later["notLookedForThen"] == ["built"], later
    print("resting objects, posting and hanging, built-in counting and opt-in reports passed")


def baselines(out, engine):
    lab = Lab(out, engine, "bases",
              box("crate", 0.4, [0.5, 0.97, 0], "dynamic"),
              box("cup", [0.08, 0.1, 0.08], [-0.5, 0.87, 0]))
    head = lab.head()
    assert lab.lint("start", save="start")["saved"]["findings"] == 2
    saved = json.loads((lab.folder / ".engine/lint/start.json").read_text())
    assert saved["revision"] == head == lab.head() and len(saved["findings"]) == 2
    again = lab.lint("again", against="start")
    assert again["issues"] == [] and again["against"]["same"] == 2
    lab.patch("aside", shift("crate", [0.6, 0.97, 0]))
    assert lab.lint("aside", against="start")["issues"] == []
    lab.patch("lower", shift("crate", [0.7, 0.95, 0]), shift("cup", [-0.4, 0.85, 0]))
    after = lab.lint("after", against="start")
    change = after["against"]
    assert [change[k] for k in ("new", "worse", "solved", "gone")] == [0, 1, 1, 0], after
    assert change["solvedList"][0]["between"] == ["cup"]
    assert len(after["issues"]) == 1 and "It was 30.0 before" in after["issues"][0]["message"]
    assert lab.lint("history", revision=head, against="start")["against"]["same"] == 2
    refused(lambda: lab.lint("missing", against="other"), 'save: "other"')
    print("persistent baselines across revisions, history and changing severity passed")


def lamps(out, engine):
    lab = Lab(out, engine, "lamps", box("shade", 0.4, [3, 1, 0]),
              light("good", [0, 1.5, 0]),
              light("shut", [3, 0.95, 0]),
              light("lost", [0, 60, 0]),
              light("pressed", [0, 0.82, 0], [0, -1, 0]),
              light("raised", [0.3, 0.82, 0], [0, 1, 0], radius=0.5),
              light("ghost", [3, 1, 0], shadow="none"))
    dark = [f for f in lab.lint("dark")["issues"] if f["kind"] == "dark"]
    assert sorted((f["target"], f.get("with")) for f in dark) == [
        ("lost", None), ("pressed", "table"), ("raised", None), ("shut", "shade")], dark
    assert abs(next(f["mm"] for f in dark if f["target"] == "shut") - 150) < 1
    print("point lights, spot beams, shadow opt-out and blocker depth passed")


def colliders(out, engine):
    lab = Lab(out, engine, "colliders",
              box("fits", 1, [5, 0.5, 0], "static"),
              box("wide", 1, [10, 0.5, 0], "static", half=[0.8, 0.5, 0.5]),
              box("slim", 1, [15, 0.5, 0], "static", half=[0.3, 0.5, 0.5]),
              box("slim_too", 1, [20, 0.5, 0], "static", half=[0.3, 0.5, 0.5]),
              create("alone", [1.25, 0.4, 0], Body=dict(
                  kind="static", shape=dict(type="box", halfExtents=[0.25, 0.4, 0.5]))))
    assert "collider" not in lab.lint("default")["counts"]
    report = lab.lint("compare", kinds=["collider"])
    assert report["ok"] and len(report["issues"]) == 3, report
    for item, (name, mm) in zip(report["issues"], [("alone", 500), ("wide", 300), ("slim", 200)]):
        assert item["target"] == name and abs(item["mm"] - mm) < 3, report
    assert "1 more `box`" in report["issues"][-1]["message"]
    print("physics and visible hulls measured in both directions with repeat counts passed")


def motion(out, engine):
    lab = Lab(out, engine, "motion",
              box("shelf", [1, 0.1, 1], [4, 1, 0]),
              box("leg", [0.1, 0.95, 0.1], [4.4, 0.475, 0]),
              box("ball", 0.2, [4, 2, 0], "dynamic", "sphere"))
    run = lab.client("run.start", seat=0, revision=lab.head(), requestKey="run")["run"]
    lab.client("run.step", run=run, expectedTick=0, ticks=90, requestKey="fall")
    report = lab.lint("fall", run=run, ticks=[0, 90])
    hits = [f for f in report["issues"] if f["kind"] == "moving"]
    assert len(hits) == 1 and (hits[0]["target"], hits[0]["with"]) == ("ball", "shelf"), report
    start, end = hits[0]["ticks"]
    assert (start, hits[0]["worstAt"], end, hits[0]["mm"]) == (26, 28, 29, 81.1), hits
    before = lab.lint("before", run=run, ticks=[0, start - 1])
    assert "moving" not in before["counts"]
    near = lab.lint("near", run=run, ticks=[0, 90], near=400)
    gap, = [f for f in near["issues"] if f.get("with") == "leg" and f["kind"] == "near"]
    assert gap["ticks"] == [28, 28] and gap["mm"] == 150 and "250 mm" in gap["message"], near
    refused(lambda: lab.lint("outside", run=run, ticks=[0, 91]), "90 ticks")
    lab.client("run.step", run=run, expectedTick=90, ticks=1, requestKey="continue")
    print("read-only replay, moving intersections, tick ranges and near misses passed")


SLIDE = """@derive(std.Json)
pub struct State {
    pub travel: f32 = 0.0f32
}

pub fn step(mut s: State, mut f: pe.Frame) {
    s.travel += f.input("moveX") * 0.1f32
    f.set_translation("cart", [4.0f32 + s.travel, 1.0f32, 0.0f32])
}
"""


def scripted(out, engine):
    cart = box("cart", 0.2, [4, 1, 0])
    cart["components"]["Driver"] = {}
    lab = Lab(out, engine, "scripted", cart, box("panel", [0.2, 0.8, 0.8], [4.5, 1, 0]),
              dict(op="script.set", id="game", source=SLIDE))
    revision = lab.head()
    run = lab.client("run.start", seat=0, revision=revision, requestKey="run")["run"]
    lab.client("run.step", run=run, expectedTick=0, ticks=3, requestKey="wait")
    lab.client("run.input", run=run, expectedTick=3, requestKey="go",
               command=dict(id="go", action="input", input=dict(moveX=1)))
    lab.client("run.step", run=run, expectedTick=3, ticks=11, requestKey="drive")
    options = dict(run=run, kinds=["moving"], ticks=[0, 14])
    first = lab.lint("first", **options)
    assert first["revision"] == revision and len(first["issues"]) == 1, first
    hit = first["issues"][0]
    assert (hit["target"], hit["with"], hit["worstAt"]) == ("cart", "panel", 8), hit
    assert hit["ticks"] == [7, 9] and hit["mm"] > 90, hit
    # Editing both the scene and the script cannot change a saved run.
    lab.patch("move", shift("panel", [9, 1, 0]),
              dict(op="script.set", id="game", source=SLIDE.replace("+ s.travel", "- s.travel")))
    latest = lab.head()
    assert latest != revision
    assert lab.lint("recorded", **options) == first
    assert lab.lint("present")["revision"] == latest
    assert lab.head() == latest
    assert lab.client("run.step", run=run, expectedTick=14, ticks=1, requestKey="again")["tick"] == 15
    print("scripted travel, delayed input, replay after editing and continuation passed")


def main():
    cases = {f.__name__: f for f in (faults, support, baselines, lamps, colliders, motion, scripted)}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--only", choices=cases)
    args = parser.parse_args()
    with workplace(args.out, "model-lint-") as out:
        for name, case in cases.items():
            if not args.only or name == args.only:
                case(out, args.engine.resolve())


if __name__ == "__main__":
    main()
