"""Cross a level boundary during A*. Check the outgoing and incoming tickets."""
import json
import math
from engine_fixture import fixture, sample


def crossing(project):
    c = project.call
    operations = json.loads(sample("navigation","json"))[:4]
    operations[3]["at"] = [-3.25,.9,.25]
    catalog = {
        "version":1, "initial":"shore", "shared":["camera","courier"], "leadTicks":3,
        "references":["courier","marker","post"],
        "scenes":{"shore":{},"vault":{"roots":["post"],
                   "terrain":{"form":"flat","elevation":1.25,"water":"dry"}}},
    }
    for landmark,x in [("marker",-1),("post",1)]:
        operations.append(dict(op="create",id=landmark,at=[x,.7,-1.2],components={
            "Body":{"kind":"static","shape":{"type":"box","halfExtents":[.3,.7,.4]}}
        }))
    source = """
function step(f) {
  const first = f.level.id === "shore"
  const actor = f.actors.courier
  const goal = first ? [3.25,0,.25] : [2.875,1.25,.125]
  if (actor.navigation?.status === "arrived" && !f.state.done) f.state.done=f.tick
  const out = {actors:{courier:{navigate:{to:goal}}},state:f.state}
  if (f.tick===3) out.level={
    to:"vault", carry:{entities:["courier"]},
    place:{courier:{translation:[-2.875,2.15,.125],stop:true}}}
  return out
}
return {step}
"""
    operations += [
        dict(op="script.set",id="game",source=source),
        dict(op="level.configure",value=catalog),
        dict(op="navigation.configure",value=dict(bounds=[-4,-2,4,2],cell=.5,expansionsPerTick=1)),
        dict(op="navigation.configure",level="vault",
             value=dict(bounds=[-4,-2,4,2],cell=.25,expansionsPerTick=3))]
    revision = c("scene.patch",base=c("session.attach")["revision"],ops=operations,
                 requestKey="build-levels")["revision"]

    def route(level,to):
        result = c("navigation.route",level=level,actor="courier",to=to)
        assert result["reachable"] and result["status"] == "ready"
        return result["ticket"]

    shore = route("shore",[3.25,0,.25])
    vault = route("vault",[2.875,1.25,.125])
    assert shore["meshRevision"] != vault["meshRevision"]
    assert c("navigation.check",level="vault",ticket=shore)["reason"] == "meshChanged"
    assert c("navigation.check",level="vault",ticket=vault)["valid"]
    c("navigation.configure",level="vault",base=revision,dryRun=True,
      value=dict(bounds=[-4,-2,4,2],blockers=["marker"]),reject="marker")
    assert c("session.attach")["revision"] == revision

    run = c("run.start",revision=revision,seat=0,requestKey="play")["run"]

    def step(a,b,key):
        c("run.step",run=run,expectedTick=a,ticks=b-a,requestKey=key)
        nav = c("navigation.query",run=run,query=dict(type="inspect",actor="courier"))
        play = c("play.inspect",run=run)
        return play,nav

    before,a = step(0,5,"pending")
    snap = c("run.snapshot",run=run,expectedTick=5,requestKey="save")["snapshot"]
    assert a["meshRevision"] == shore["meshRevision"]
    assert a["follower"]["status"] == "planning" and a["follower"]["totalExpansions"] == 5
    assert before["level"]["id"] == "shore" and before["level"]["pending"]["to"] == "vault"
    loaded,b = step(5,6,"load")
    assert b["meshRevision"] == vault["meshRevision"]
    assert b["follower"]["target"] == vault["to"] and b["follower"]["totalExpansions"] == 3
    assert loaded["level"]["id"] == "vault" and loaded["level"]["entered"] == 6
    assert loaded["level"]["refs"]["courier"]["handle"] == before["level"]["refs"]["courier"]["handle"]
    assert loaded["level"]["refs"]["marker"]["status"] == "unloaded"
    assert loaded["level"]["refs"]["post"]["status"] == "loaded"
    stale = c("navigation.query",run=run,query=dict(type="routeCheck",ticket=shore))
    assert not stale["valid"] and stale["reason"] == "meshChanged"
    final,d = step(6,190,"arrive")
    assert d["follower"]["status"] == "arrived"
    assert 6 < final["state"]["done"] < 190
    actor = c("play.actors",run=run,id="courier")["rows"][0]
    assert actor["support"] == "@terrain" and math.isclose(actor["translation"][1],2.15,abs_tol=.005)
    c("run.restore",run=run,snapshot=snap,expectedTick=190,requestKey="restore")
    assert step(5,6,"reload") == (loaded,b)
    assert step(6,190,"again") == (final,d)
    result = dict(loaded=6,arrival=final["state"]["done"],stableHandle=True,oldTicket="meshChanged",
                  restoredFrontier=True)
    if project.client:
        project.export(revision)
        result["ledger"] = project.compare(run)
    return result


if __name__ == "__main__":
    with fixture("navigation-levels") as (game, _):
        print(json.dumps(crossing(game),indent=2))

