"""Author a three-level walk surface and compare the controller with its NavCells."""
from common import ROOT, gb, install
from controllers import token
import json
import math


def setup(p, unreachable):
    revision = install(p)
    nav = dict(bounds=[-3, -1.5, 3, 1.5], cell=.5,
               profiles=dict(walk=dict(radius=.2, height=1)))
    operations = [
        dict(op="game.set", field="play.sdk", value={"version": 1}),
        dict(op="terrain.configure", value=dict(form="flat", water="dry")),
        dict(op="script.set", id="game", source="return {step(){return {}}}"),
    ]
    for level in (1, 2):
        shape = dict(type="box", halfExtents=[3.4, .1, 1.9])
        operations.append(dict(
            op="create", id=f"deck{level}", at=[0, 2.4 * level - .1, 0],
            components=dict(Body=dict(kind="static", shape=shape))))
    for i in (1, 2, 3):
        actor = dict(
            Driver={},
            Extensions=dict(crowds=dict(Member=dict(id=i, group=i))),
            Body=dict(kind="kinematic", shape=dict(type="capsule", radius=.2, halfHeight=.3)))
        operations.append(dict(op="create", id=f"walker{i}",
                               at=[2.25 if i == 2 else -2.25, .5 + 2.4 * (i - 1), .25],
                               components=actor))
    operations.append(dict(op="navigation.configure", value=nav))
    revision = p.call("scene.patch", base=revision, ops=operations,
                      requestKey="decks")["revision"]
    cells = []
    while True:
        page = p.call("navigation.inspect", revision=revision, table="cells",
                      profile="walk", offset=len(cells), limit=128)
        cells.extend(page["rows"])
        if page["next"] is None:
            break
    assert len(cells) == 216
    assert all(row["id"] == i for i, row in enumerate(cells))
    assert all(row["support"] == cells[e["to"]]["support"]
               for row in cells for e in row["edges"])

    def cell(foot):
        rows = [v["id"] + 1 for v in cells if math.dist(v["foot"], foot) < .0001]
        assert len(rows) == 1
        return rows[0]

    goals = []
    for i in (1, 2, 3):
        x = -2.25 if i == 2 else 2.25
        y = 2.4 * (i - 1)
        floor = y + 2.4 if unreachable and i == 1 else y
        support = "@terrain" if i == 1 else f"deck{i - 1}"
        goals.append(dict(id=i, standing=y + .5, cell=cell([x, floor, .25]),
                          to=[x, floor + .5, .25], support=token(support)))
    plan = dict(profile=token("walk"), goals=goals,
                surfaces=[0] + [token(c["support"]) for c in cells])
    code = (ROOT / "examples/bridges.game.psy").read_text()
    source = "const plan=" + json.dumps(plan, separators=(",", ":")) + "\n" + code
    revision = p.call("scene.patch", base=revision, requestKey="script",
                      ops=[dict(op="script.set", id="game", source=source)])["revision"]
    return revision, goals


def crossing(p, unreachable=False):
    revision, goals = setup(p, unreachable)
    game = p.call("run.start", revision=revision, requestKey="walk")["run"]

    def step(start, t, prefix):
        row = p.call("run.step", run=game, expectedTick=start, ticks=t - start,
                     requestKey=prefix + str(t))
        assert row["tick"] == t, row
        state = p.call("play.inspect", run=game)["state"]
        assert not state.get("failure"), state.get("failure")
        assert state["checks"] == (t - 1) * 3 and state["maxVertical"] < .003
        assert state["map"]["cells"] == 216 and state["map"]["edges"] == 1416
        return dict(digest=row["digest"], tick=t, state=state)

    start = 0
    samples = []
    for t in (2, 8, 17, 35, 65, 92, 125, 168, 240):
        samples.append(step(start, t, "step"))
        start = t
        if t == 65:
            checkpoint = p.call("run.snapshot", run=game, expectedTick=65,
                                requestKey="save")["snapshot"]
    state = samples[-1]["state"]
    assert state["minSeparation"] < .09
    for i, (expected, row) in enumerate(zip(goals, state["walk"])):
        if i == 0 and unreachable:
            assert row["status"] == 4 and abs(row["x"] + 2.25) < .03, row
        else:
            assert row["status"] == 2 and row["cell"] == expected["cell"], row
            assert abs(row["x"] - expected["to"][0]) < .14
    p.call("run.restore", run=game, snapshot=checkpoint, expectedTick=240, requestKey="restore")
    assert step(65, 240, "replay") == samples[-1]
    return dict(disconnected=unreachable, goals=goals, samples=samples, revision=revision)


if __name__ == "__main__":
    for unreachable in (False, True):
        with gb.sandbox() as p:
            print(json.dumps(crossing(p, unreachable), indent=2))

