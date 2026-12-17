"""Traverse a collision LOD after an upstream layer regenerates a curved trail."""
import json
import math
from engine_fixture import fixture, sample


def trail(project):
    c = project.call
    curve = dict(kind="catmullRom", points=[[-5,.2,1.25],[0,.2,-1.2],[5,.2,1.25]],
                 conform=True, widths=[.75,.9,.75])
    sweep = dict(curve=curve, segments=32, profile=[[-1,0],[0,.01],[1,0]], lods=[16,8])
    recipe = dict(sweep=sweep, collision=True, collisionLod=1, appearance={"color":"#957150"})
    ops = json.loads(sample("navigation","json"))
    actor = next(op for op in ops if op.get("id") == "courier")
    actor["at"] = [-4.125,1.107,.875]
    actor["components"]["Body"]["terrain"] = False
    nav = dict(bounds=[-6,-3,6,3], cell=.25, profiles={"walk":{"terrain":False}})
    to = [4.125,.207,.875]
    src = """
function step(f) {
  const actor = f.actors.courier
  const nav = actor.navigation
  if (nav?.status === "arrived" && !f.state.arrived) f.state.arrived = f.tick
  if (actor.movement?.support) f.state.support = actor.movement.support
  return {actors:{courier:{navigate:{to:[4.125,0.207,0.875]}}}}
}
return {step}
"""
    brush = dict(type="brush", value=dict(center=[0,-1.2],radius=3,add=.45))
    operations = ops[:3]+[
        dict(op="script.set",id="game",source=src),
        dict(op="geometry.layer",id="rise",input=brush,enabled=False),
        dict(op="geometry.layer",id="tread",dependsOn=["rise"],
             input=dict(type="curvePath",value=dict(curve=curve,width=1.5,segments=32))),
        dict(op="geometry.generate",id="trail",recipe=recipe),actor,
        dict(op="navigation.configure",value=nav)
    ]
    rev = c("scene.patch",base=c("session.attach")["revision"],
            ops=operations,requestKey="trail")["revision"]
    assert c("geometry.layers")["rows"][1]["blockedBy"] == ["rise"]
    shape = c("geometry.inspect",id="trail")["info"]
    assert shape["collisionLod"] == 1
    route = c("navigation.route",actor="courier",to=to)
    assert route["reachable"] and max(v[1] for v in route["path"]) < .22
    before = c("terrain.sample",points=[[12,.5],[0,-1.2]])["samples"]
    assert before[1]["height"] == 0

    def verify_uv():
        levels = c("geometry.sweep",items=[sweep],buffers=True)["rows"][0]["levels"]
        assert [l["triangles"] for l in levels] == [128,64,32]
        for level in levels:
            vs = [uv[1] for uv in level["mesh"]["uv"]]
            assert vs == sorted(vs) and len(vs) % 3 == 0
            assert all(vs[i+3] > vs[i] == vs[i+1] == vs[i+2] for i in range(0,len(vs)-3,3))
        return levels[0]["mesh"]["uv"][-1][1]

    distance_before = verify_uv()
    raised = c("geometry.layer",id="rise",enabled=True,base=rev,requestKey="rise")
    rev = raised["revision"]
    distance_after = verify_uv()
    assert distance_after > distance_before
    assert raised["details"]["affectedOutputs"] == 1
    rows = c("geometry.layers")["rows"]
    assert all(r["active"] for r in rows)
    assert rows[0]["outputs"] == ["trail"] and rows[1]["cost"]["pathSegments"] == 32
    updated = c("geometry.inspect",id="trail")["info"]
    assert all(a["digest"] != b["digest"] for a,b in zip(shape["levels"],updated["levels"]))
    sample_after = c("terrain.sample",points=[[12,.5],[0,-1.2]])["samples"]
    for prop in ("height","normal","grade","waterDepth","onPath","walkable"):
        assert before[0][prop] == sample_after[0][prop]
    assert math.isclose(sample_after[1]["height"],.45,abs_tol=.0001)
    assert sample_after[1]["onPath"]
    ray = dict(type="ray",origin=[0,4,-1.2],direction=[0,-1,0],distance=10)
    hits = c("geometry.query",items=[ray])["rows"][0]["hits"]
    assert hits[0]["id"] == "trail" and math.isclose(hits[0]["point"][1],.66,abs_tol=.0002)
    assert hits[1]["id"] == "@terrain" and math.isclose(hits[1]["point"][1],.45,abs_tol=.0002)
    stale = c("navigation.check", ticket=route["ticket"])
    assert not stale["valid"] and stale["reason"]=="meshChanged"
    after = c("navigation.route",actor="courier",to=to)
    assert after["reachable"] and after["meshRevision"] != route["meshRevision"]
    assert min(v[2] for v in after["path"]) < -.3 and max(v[1] for v in after["path"]) > .54
    proof = c("navigation.prove",actor="courier",goal={"to":to},ticks=300,stride=5)
    assert proof["controllerVerified"] and proof["unsupportedTicks"] == 0, proof["agent"]
    assert proof["supports"] == ["trail"] and all(v["support"] == "trail" for v in proof["trace"])
    assert proof["maxPenetration"] < .003
    run = c("run.start",revision=rev,seat=0,requestKey="start")["run"]
    assert c("physics.query",run=run,query=ray)["hits"] == hits
    ticks = proof["duration"]+1
    c("run.step",run=run,expectedTick=0,ticks=ticks,requestKey="cross")
    state = c("play.inspect",run=run)["state"]
    assert state == dict(arrived=ticks,support="trail"), state
    info = dict(duration=proof["duration"],distance=proof["distance"],supported=True,
                uvContinuous=True,collisionTriangles=updated["levels"][1]["triangles"],
                unchangedNeighbor=True,dependency=True,meshInvalidation=True)
    if project.client:
        project.export(rev)
        info["ledger"] = project.compare(run)
    restored = c("geometry.layer",id="rise",enabled=False,base=rev,requestKey="lower")
    assert c("geometry.inspect",id="trail",revision=restored["revision"])["info"] == shape
    assert c("navigation.check",ticket=route["ticket"])["valid"]
    return info


if __name__ == "__main__":
    with fixture("navigation-trail") as (game, _):
        print(json.dumps(trail(game),indent=2))
