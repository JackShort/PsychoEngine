"""End-to-end free surface, pressure, replay and WebGPU checks."""
import copy
import json
import math
import subprocess
from engine_fixture import ROOT, fixture, sample


def check(project, browser):
    call = project.call
    assert not call("water.inspect")["configured"]
    ops = json.loads(sample("water", "json"))
    ops.append({"op":"script.set", "id":"game", "source":sample("water", "js")})
    points = [[2,-.5,1],[-4,0,-2],[12,0,-4],[12,1,0],[18,0,0],[1,-3,0]]
    built = call("script.run", requestKey="write", input=dict(ops=ops, points=points),
                 source="""
      const scene = await call("scene.patch", {base:ctx.revision,ops:ctx.input.ops,requestKey:"create"})
      const request = {revision:scene.revision,points:ctx.input.points}
      const opening = await call("water.sample",request)
      const trough = await call("water.sample",{...request,tick:120})
      return {revision:scene.revision,opening,trough}
    """)["result"]
    rev = built["revision"]
    bay, cut, channel, fall, land, ground = built["opening"]["samples"]
    assert bay["kind"]=="lake" and math.isclose(bay["height"], .2, abs_tol=.0001)
    assert bay["submerged"] and math.isclose(bay["depth"], .7, abs_tol=.0001)
    assert math.isclose(bay["waterDepth"], 2.2, abs_tol=.0001)
    assert cut is land is ground is None
    assert channel["velocity"] == [0,-.1875,1.5] and channel["height"] == 2.5
    assert fall["kind"] == "waterfall" and fall["velocity"] == [0,-5,0] and not fall["submerged"],fall
    low = built["trough"]["samples"][0]
    assert math.isclose(low["height"], -.2, abs_tol=.0001)
    assert project.mcp("water.sample", points=points, tick=120) == built["trough"]
    config = call("water.inspect")
    assert config["configured"] and config["limits"]["storageBytes"] == 4096
    land = call("terrain.sample", points=[[2,1],[18,0]], tick=120)["samples"]
    assert land[0]["waterLevel"] == low["height"] and not land[0]["walkable"]
    assert land[1]["waterLevel"] is None and land[1]["walkable"]
    assert call("project.validate")["verdict"] == "pass"
    bad = copy.deepcopy(config["hydrology"])
    bad["bodies"][0]["waves"][0]["amplitude"] = 5
    call("water.configure", base=rev, value=bad, dryRun=True, reject="steepness")
    call("water.sample", points=[[1,0,30000]], reject="coordinates")
    call("water.sample", points=[[0,0,0]]*257, reject="256")
    assert call("session.attach")["revision"] == rev
    run = call("run.start", revision=rev, seat=0, requestKey="play")["run"]

    def advance(start, end, key):
        call("run.step", run=run, expectedTick=start, ticks=end-start, requestKey=key)
        return call("play.inspect", run=run)

    assert advance(0,60,"first")["state"]["matches"]
    early = call("play.actors", run=run, id="buoy")["rows"][0]["translation"]
    assert call("water.query", run=run, points=[early])["samples"][0]["wake"] == 0
    snap = call("run.snapshot", run=run, expectedTick=60, requestKey="save")["snapshot"]
    final = advance(60,120,"drift")
    actors = {e["id"]:e for e in call("play.actors", run=run)["rows"]}
    skiff = actors["skiff"]["translation"]
    buoy = actors["buoy"]["translation"]
    assert math.isclose(skiff[0], 2., abs_tol=.005) and buoy[0]>-1.95, actors
    probes = points[:2]+[skiff,[buoy[0],1,buoy[2]],[skiff[0]-2,0,skiff[2]+.96]]
    water = call("water.query", run=run, points=probes)
    pool, old, now, surface, wake = water["samples"]
    assert water["tick"] == 120 and pool["height"] == low["height"]
    assert old["kind"]=="lake" and now is None
    assert wake["wake"]>.1, wake
    assert abs(surface["height"]-buoy[1])<.47 and surface["wake"]>.12, (surface,buoy)
    call("run.restore", run=run, snapshot=snap, expectedTick=120, requestKey="restore")
    assert advance(60,120,"again") == final
    assert call("water.query", run=run, points=probes) == water
    advance(120,210,"past")
    past = call("play.actors", run=run, id="buoy")["rows"][0]["translation"]
    assert call("water.query", run=run, points=[past])["samples"][0]["wake"] == 0
    info = dict(cli=True, psychoscript=True, mcp=True, restore=True,
                buoy=buoy, wake=wake["wake"], crossing=surface["wake"], refusals=3)
    if project.client:
        project.export(rev)
        info["ledger"] = project.compare(run)
    if browser:
        fixture_file = project.temp / "probes.json"
        subprocess.run(["cargo","test","--locked","-q","-p","world","--features","compiler",
                        "--lib","water::tests::gpu_agreement_fixture"], cwd=ROOT,
                       env=dict(project.env, WATER_PROBES=str(fixture_file)), check=True)
        gpu = json.loads(project.node("water_gpu.mjs",fixture_file))
        assert gpu["compiled"] and gpu["compared"] > 3000, gpu
        info["gpu"] = gpu
    clear = call("water.clear", base=rev, requestKey="clear")
    assert not call("water.inspect", revision=clear["revision"])["configured"]
    return info


if __name__ == "__main__":
    with fixture("water") as (game, graphical):
        print(json.dumps(check(game, graphical), indent=2))
