"""Exercise a blank-project crossing on the native host and exported Wasm."""
from copy import copy
import json

from engine_fixture import fixture, ROOT


def check(p):
    public = copy(p)
    public.session = None
    c = public.call
    topic = c("search", query="scene", kind="gameplay")["matches"][0]["name"]
    assert topic == "gameplay.scene"
    signature = c("describe", name=topic)["declaration"]
    declarations = c("sdk.types")["declarations"]
    for text in [signature, "interface SceneHit", "interface Obstruction", "interface NavigationTrack",
                 "navigate?:NavigationGoal", "type BodyAction", "type SceneReply"]:
        assert text in declarations, text
    c = p.call
    report = c("script.run", requestKey="author",
               source=(ROOT / "tests/fixtures/navigation_sdk.psy").read_text())["result"]
    route, rev = report["route"], report["revision"]
    assert route["reachable"] and route["via"][0]["id"] == "crossing"
    assert not route["controllerVerified"]
    assert c("navigation.check", ticket=route["ticket"])["valid"]
    run = c("run.start", revision=rev, seat=0, requestKey="play")["run"]
    marks = {}

    def step(start, stop, key):
        result = c("run.step", run=run, expectedTick=start, ticks=stop - start, requestKey=key)
        assert result["tick"] == stop and not result.get("error"), result
        if stop in marks:
            assert marks[stop] == result["digest"]
        marks[stop] = result["digest"]
        entry = c("play.actors", run=run, id="courier",
                  fields=["translation", "navigation", "movement", "support", "grounded"])["rows"][0]
        assert entry["grounded"] and entry["movement"]["grounded"]
        return entry

    def snapshot(tick):
        result = c("run.snapshot", run=run, expectedTick=tick, requestKey=f"save-{tick}")
        assert result["tick"] == tick and result["digest"] == marks[tick]
        return result["snapshot"]

    def restore(before, tick, saved):
        result = c("run.restore", run=run, expectedTick=before,
                   snapshot=saved, requestKey=f"load-{tick}")
        assert result["tick"] == tick and result["digest"] == marks[tick]

    ride, stop, end = 172, 238, 360
    aboard = step(0, ride, "cross")
    assert aboard["navigation"]["status"] == "riding" and aboard["support"] == "deck"
    assert abs(aboard["translation"][0]) < .04
    midway = snapshot(ride)
    blocked = step(ride, stop, "gate")
    nav = blocked["navigation"]
    assert nav["status"] == "blocked" and nav["invalidations"] == 1, nav
    assert nav["blocked"]["body"] == nav["invalidated"]["body"] == "gate"
    held = snapshot(stop)
    state = c("play.inspect", run=run)["state"]
    assert state["ticket"] == route["ticket"]
    stale = dict(type="routeCheck", ticket=route["ticket"], fromIndex=state["eastIndex"])
    invalid = p.mcp("navigation.query", run=run, query=stale)
    assert invalid["changed"] and not invalid["valid"] and invalid["blocked"] == state["obstruction"]
    assert state["deferred"] == "gate"
    restore(stop, ride, midway)
    assert step(ride, stop, "repeat-gate") == blocked
    arrived = step(stop, end, "arrive")
    assert arrived["navigation"]["status"] == "arrived" and arrived["support"] == "east", arrived
    assert arrived["translation"][0] == route["to"][0]
    clear = c("navigation.query", run=run, query=stale)
    assert clear["changed"] and clear["valid"] and clear["blocked"] is None
    restore(end, stop, held)
    assert step(stop, end, "repeat-arrival") == arrived
    final = c("play.inspect", run=run)["state"]
    assert final["unsupported"] == 0
    assert final["uphill"] and final["downhill"] and .59 < final["rise"] < .61
    assert final["slope"] >= 110 and final["ride"] >= 48 and final["east"] >= 120
    assert final["board"] < ride < final["proof"]["entered"] < final["closed"] < stop
    assert stop < final["open"] < final["done"] <= end
    assert final["proof"]["blocked"] == final["proof"]["waiting"] == 24
    profile = c("run.profile", run=run)
    assert profile["digest"] == marks[end]
    rows = {r["module"]: r for r in profile["rows"]}
    queries = rows["transit"]["scene"]
    assert queries["calls"] == queries["builds"] == queries["previews"] == end
    assert queries["items"] == 6 * end and queries["hits"] > end
    assert queries["candidates"] * 24 < queries["fullScan"]
    assert queries["boundsTests"] * 3 < queries["fullScan"]
    assert rows["world"]["scene"]["routes"] == 4
    assert rows["transit"]["instructionBudget"] == 50000 * end
    evidence = dict(revision=rev, digests=marks, restore=[ride, stop],
                    phaseTicks={k:final[k] for k in ("slope", "ride", "east")},
                    rise=final["rise"], unsupported=final["unsupported"],
                    sensor=final["proof"]["entered"], blocked=final["closed"], clear=final["open"],
                    arrival=final["done"], obstruction=invalid["blocked"], queries=queries)
    if p.client:
        p.export(rev)
        evidence["ledger"] = p.compare(run)
        evidence["wasm"] = json.loads(p.node("navigation_sdk.mjs", p.base, p.temp / "recording.json",
                                             json.dumps(marks)))
    return evidence


if __name__ == "__main__":
    with fixture("navigation-sdk") as (project, _):
        print(json.dumps(check(project), indent=2))
