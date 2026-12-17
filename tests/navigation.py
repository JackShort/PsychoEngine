"""Author a crossing through Psychoscript and test the controller through the public layer."""
import json
from engine_fixture import fixture, sample

UI = {
    "jsx": """
function view(v) {
  if (v.game.phase === "menu") return <screen id="title">
    <button id="begin" autofocus onPress="start">Begin</button>
  </screen>
  return <screen id="hud"><text id="status">{v.game.play?.phase || "Start"}</text></screen>
}
function handle(e,s,v) {
  if(e.action==="start")command("start")
}
""",
    "css": """
screen{padding:16px;gap:8px}
button{background:#23242b;color:white;height:42px;width:120px}
button:focus{background:#366852}
"""
}


def crossing(project, browser):
    c = project.call
    assert not c("navigation.inspect")["configured"]
    ops = json.loads(sample("navigation", "json"))
    ops += [dict(op="script.set", id="game", source=sample("navigation","js")),
            dict(op="ui.set", source=UI)]
    result = c("script.run", requestKey="write", input=dict(ops=ops), source="""
      const scene = await call("scene.patch", {base:ctx.revision,ops:ctx.input.ops,requestKey:"create"})
      const route = await call("navigation.route", {
        revision:scene.revision, actor:"courier", to:[4.25,0,0.25]
      })
      return {revision:scene.revision,route}
    """)["result"]
    rev, route = result["revision"], result["route"]
    assert route["status"] == "ready" and route["reachable"]
    assert not route["controllerVerified"] and len(route["polygons"]) >= 4
    ticket = route["ticket"]
    assert c("navigation.check", ticket=ticket)["valid"]
    static = c("navigation.inspect", actor="courier")
    assert static == project.mcp("navigation.inspect", actor="courier")
    assert static["stats"]["accepted"] == 200 and static["polygons"] == 10
    assert static["stats"]["portals"] == 36 and static["blockerCount"] == 1
    areas = c("navigation.inspect", table="regions", actor="courier")
    assert areas["blockedCells"] > 0 and areas["reachableCells"] > 100
    assert areas["unreachableCells"] + areas["reachableCells"] == areas["freeCells"]
    assert areas["freeCells"] + areas["blockedCells"] == 200
    page = c("navigation.inspect", table="cells", actor="courier", limit=6,
             expectedRevision=route["navigationRevision"])
    assert page["next"] == 6 and page["total"] == 200
    assert c("navigation.inspect", table="cells", offset=page["next"], limit=1)["rows"][0]["id"] == 6
    c("navigation.inspect", table="cells", expectedRevision="expired", reject="revision changed")
    c("navigation.configure", base=rev, value=dict(bounds=[-6,-3,6,3],cell=.01),
      dryRun=True, reject="cell")
    c("navigation.route", actor="courier", to=ticket["to"], **{"from":[0,0,0]}, reject="choose one")
    c("navigation.check", ticket=dict(ticket, cells=[900000]), reject="invalid navigation ticket")
    goal = dict(to=ticket["to"], speed=3)
    action = dict(type="teleport", value=dict(translation=[0,.65,.25], rotation=[0,0,0,1]))
    c("navigation.prove", actor="courier", goal=goal, changes=[dict(tick=1,id="courier",action=action)],
      reject="another live body")
    assert c("session.attach")["revision"] == rev
    proof = dict(actor="courier", goal=goal, ticks=300, stride=20,
                 changes=[dict(tick=41, id="crate", action=action)])
    checked = c("navigation.prove", **proof)
    assert checked["controllerVerified"] and checked["arrived"], checked["agent"]
    assert checked["unsupportedTicks"] == 0 and checked["steppedTicks"] > 0
    assert checked["supports"] == ["@terrain","curb"]
    assert checked["agent"]["invalidations"] == 1 and checked["agent"]["plans"] == 2
    assert checked["agent"]["invalidated"]["body"] == "crate"

    run = c("run.start", revision=rev, seat=0, requestKey="play")["run"]
    def query(kind="inspect", **params):
        return c("navigation.query", run=run, query=dict(type=kind,**params))
    def advance(start,end,key):
        c("run.step", run=run, expectedTick=start, ticks=end-start, requestKey=key)
        return c("play.inspect", run=run)

    live = query("prove", **proof)
    assert live["trace"] == checked["trace"] and live["startTick"] == 0
    advance(0,2,"begin")
    planning = query(actor="courier")
    assert planning["follower"]["status"] == "planning"
    assert planning["runtime"]["spent"] <= 5 and planning["follower"]["visited"] > 0
    assert query("routeCheck",ticket=ticket)["valid"]
    snapshot = c("run.snapshot", run=run, expectedTick=2, requestKey="save")["snapshot"]
    advance(2,41,"insert")
    stale = query("routeCheck", ticket=ticket)
    detour = query("route", actor="courier", to=ticket["to"])
    assert detour["reachable"]
    assert stale["changed"] and not stale["valid"] and stale["blocked"]["body"] == "crate", stale
    end = advance(41,260,"go")
    arrived = query(actor="courier")
    assert arrived["follower"]["status"] == "arrived"
    assert arrived["follower"]["path"][-1] == ticket["to"]
    assert end["state"] == dict(phase="arrived",replans=1,short="budget",stepped=True,
                                arrival=checked["duration"]+1), end["state"]
    c("run.restore", run=run, snapshot=snapshot, expectedTick=260, requestKey="restore")
    assert planning == query(actor="courier")
    assert end == advance(2,260,"repeat")
    assert arrived == query(actor="courier")

    info = dict(cli=True, psychoscript=True, mcp=True, restore=True, refusals=5,
                cells=static["stats"]["accepted"], polygons=static["polygons"],
                portals=static["stats"]["portals"], duration=checked["duration"],
                unsupported=checked["unsupportedTicks"], plans=checked["agent"]["plans"],
                expansions=checked["agent"]["totalExpansions"], invalidated=stale["invalidatedAt"])
    if project.client:
        project.export(rev)
        info["ledger"] = project.compare(run)
    if browser:
        info["browser"] = json.loads(project.node("navigation_browser.mjs", project.dist))
        assert info["browser"]["arrival"] == end["state"]["arrival"]
        observed = c("view.diagnose", run=run, build=project.build, tick=41,
                     width=512, height=320, warmup=3, passes=["color","ids"],
                     camera=dict(eye=[0,11,6],target=[0,0,0],fov=53), xray=True,
                     overlays=["navigation"], requestKey="overlay",
                     navigation=dict(profile="walk",actor="courier",to=ticket["to"]))
        assert observed["verdict"] == "pass" and observed["summary"]["unchanged"], str(observed)[:900]
        drawn = observed["summary"]["navigation"]
        assert drawn["source"] == "play.navigation" and drawn["meshRevision"] == detour["meshRevision"]
        assert drawn["navigationRevision"] == detour["navigationRevision"]
        assert drawn["blocked"] > 0 and drawn["polygons"] == static["polygons"]
        grid = c("view.records", table="navigation", evidence=observed["evidence"])
        assert grid["total"] == 12 and any("0" in row["cells"] for row in grid["rows"])
        points = c("view.records", table="path", evidence=observed["evidence"])["rows"]
        assert points[-1]["point"] == ticket["to"]
        assert c("play.inspect", run=run) == end
        info["overlay"] = dict(unchanged=True, rows=grid["total"], waypoints=len(points),
                               blocked=drawn["blocked"], portals=drawn["portals"])
    clear = c("navigation.clear", base=rev, requestKey="reset")
    assert not c("navigation.inspect", revision=clear["revision"])["configured"]
    return info


if __name__ == "__main__":
    with fixture("navigation") as (game, graphical):
        print(json.dumps(crossing(game, graphical), indent=2))
