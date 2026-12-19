"""Links, a volume, a runtime repair and a cross-level refusal through the public layer."""
import json
from engine_fixture import fixture

# The foot height of a 0.6 m body centred in a level of the fly lattice.
PITCH = 5.5 / 6
LOW, HIGH = 0.5 + 0.5 * PITCH - 0.3, 0.5 + 3.5 * PITCH - 0.3
PERCH, LANDING = [4.25, 2.5, 0.25], [4.5, HIGH, -2.5]

SCENE = [
    dict(op="game.set", field="play", value=dict(state={}, sdk=dict(version=1))),
    dict(op="game.set", field="environment.vegetation", value=0),
    dict(op="terrain.configure", value=dict(form="flat", water="dry")),
    dict(op="create", id="scout", at=[-4.25, 0.9, 0.25], components=dict(
        Driver={}, Body=dict(kind="kinematic", shape=dict(type="capsule", radius=0.3, halfHeight=0.6)))),
    dict(op="create", id="bird", at=[-4.5, LOW + 0.3, -2.5], components=dict(
        Driver={}, Body=dict(kind="kinematic", shape=dict(type="sphere", radius=0.3)))),
    dict(op="create", id="deck", at=[3, 1.25, 0], components=dict(
        Body=dict(kind="static", shape=dict(type="box", halfExtents=[3, 1.25, 4])))),
    dict(op="create", id="gate", at=[-2, 1, 0], components=dict(
        Body=dict(kind="static", shape=dict(type="box", halfExtents=[0.2, 1, 4])))),
    dict(op="navigation.configure", value=dict(
        bounds=[-6, -4, 6, 4], rebakePerTick=16, avoidance=dict(horizon=1.5),
        profiles=dict(
            walk=dict(traversal=dict(climbHeight=3)),
            fly=dict(medium="fly", radius=0.3, height=0.6, volume=dict(floor=0.5, ceiling=6))))),
]

GAME = """
function step(f) {
  const seen = f.state.seen || {}
  for (const id of ["scout", "bird"]) {
    const nav = f.actors[id].navigation
    if (nav) seen[nav.status] = true
    if (nav?.status === "arrived" && !f.state[id]) f.state[id] = f.tick
  }
  f.state.seen = seen
  const actors = {
    scout:{navigate:{to:PERCH}},
    bird:{navigate:{to:LANDING, profile:"fly"}}
  }
  if (f.tick === 30) actors.gate = {enabled:false}
  return {actors}
}
return {step}
""".replace("PERCH", json.dumps(PERCH)).replace("LANDING", json.dumps(LANDING))


def travel(project):
    c = project.call
    ops = SCENE + [dict(op="script.set", id="game", source=GAME)]
    rev = c("script.run", requestKey="write", input=dict(ops=ops), source="""
      const scene = await call("scene.patch", {base:ctx.revision,ops:ctx.input.ops,requestKey:"create"})
      return scene.revision
    """)["result"]
    # With no profile named, inspect reads the first one in ID order: fly.
    walk = c("navigation.inspect", profile="walk", actor="scout")
    assert walk == project.mcp("navigation.inspect", profile="walk", actor="scout")
    assert walk["medium"] == "walk" and walk["traversals"] >= 14, walk["traversals"]
    assert walk["stats"]["traversals"] == walk["traversals"]
    assert walk["avoidance"] == dict(enabled=True, horizon=1.5, range=3.0, neighbors=8)
    assert walk["limits"]["rebakePerTick"] == 16 and walk["limits"]["followers"] == 128
    assert "exits" not in walk
    links = c("navigation.inspect", profile="walk", table="traversals", limit=4)
    assert links["total"] == walk["traversals"] and links["next"] == 4
    assert all(row["kind"] == "climb" and row["open"] and not row["bidirectional"]
               for row in links["rows"]), links["rows"]
    fly = c("navigation.inspect", profile="fly", actor="bird")
    assert fly["medium"] == "fly" and fly["polygons"] == 0 and fly["stats"]["accepted"] > 300
    space = fly["agent"]["volume"]
    assert (space["cell"], space["floor"], space["ceiling"]) == (1, 0.5, 6), space
    assert abs(space["clearance"] - 0.1) < 1e-6

    shut = c("navigation.route", profile="walk", actor="scout", to=PERCH)
    assert shut["status"] == "blocked" and not shut["reachable"], shut
    over = c("navigation.route", actor="bird", profile="fly", to=LANDING)
    assert over["reachable"] and max(p[1] for p in over["path"]) > 3, over["path"]
    c("navigation.route", profile="walk", actor="scout", to=PERCH, toLevel="east", reject="play.levels")
    c("navigation.route", profile="walk", actor="scout", to=PERCH, exit=[0, 0, 0], reject="toLevel")
    for bad, why in [(dict(avoidance=dict(horizon=99)), "avoidance"),
                     (dict(rebakePerTick=5000), "rebakePerTick"),
                     (dict(profiles=dict(walk=dict(traversal=dict(jumpDistance=40)))), "traversal"),
                     (dict(profiles=dict(fly=dict(medium="fly", volume=dict(cell=0.1)))), "volume"),
                     (dict(links=[dict(id="fall", kind="drop", **{"from":[0, 2.5, 0], "to":[-1, 0, 0]})]),
                      "one way")]:
        c("navigation.configure", base=rev, value=dict(bounds=[-6, -4, 6, 4], **bad),
          dryRun=True, reject=why)

    run = c("run.start", revision=rev, seat=0, requestKey="play")["run"]
    def query(kind="inspect", **params):
        return c("navigation.query", run=run, query=dict(type=kind, profile="walk", **params))
    def advance(start, end, key):
        c("run.step", run=run, expectedTick=start, ticks=end - start, requestKey=key)
        return c("play.inspect", run=run)

    advance(0, 20, "begin")
    held = query(actor="scout")
    assert held["follower"]["status"] == "blocked" and "rebake" not in held["runtime"], held["follower"]
    snapshot = c("run.snapshot", run=run, expectedTick=20, requestKey="save")["snapshot"]
    advance(20, 32, "open")
    mending = query(actor="scout")
    repair = mending["runtime"]["rebake"]
    assert repair["moved"] == ["gate"] and repair["busy"] and repair["pending"] > 0, repair
    assert mending["meshRevision"] != held["meshRevision"]
    end = advance(32, 700, "go")
    done = query(actor="scout")
    repair = done["runtime"]["rebake"]
    assert not repair["busy"] and repair["pending"] == 0 and repair["columns"] > 100, repair
    assert done["follower"]["status"] == "arrived" and done["polygons"] > 0
    assert done["follower"]["path"][-1] == PERCH
    state = end["state"]
    assert {"blocked", "moving", "climbing", "arrived"} <= set(state["seen"]), state
    assert 32 < state["scout"] < 700 and 0 < state["bird"] < 700, state
    # The scout now stands on the perch, so ask for the cell beside it.
    after = query("route", to=[4.25, 2.5, 2.25], **{"from":[-4.25, 0, 0.25]})
    assert after["reachable"] and [v["kind"] for v in after["via"]] == ["climb"], after["via"]

    c("run.restore", run=run, snapshot=snapshot, expectedTick=700, requestKey="restore")
    assert held == query(actor="scout")
    assert end == advance(20, 700, "repeat")
    assert done == query(actor="scout")
    info = dict(cli=True, psychoscript=True, mcp=True, restore=True, refusals=7,
                traversals=walk["traversals"], volumeCells=fly["stats"]["accepted"],
                repairedColumns=repair["columns"], scout=state["scout"], bird=state["bird"],
                seen=sorted(state["seen"]))
    if project.client:
        # Replay the recording in the exported WebAssembly build and compare digests.
        project.export(rev)
        info["ledger"] = project.compare(run)
    return info


if __name__ == "__main__":
    with fixture("navigation-travel") as (game, _):
        print(json.dumps(travel(game), indent=2))
