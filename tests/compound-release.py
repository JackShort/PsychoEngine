"""Release two complementary L-shaped bodies sharing an offset, stepped seam."""
import hashlib
import json
import math

from compound import brick
from convex import portable_replay
from engine_fixture import fixture


def verify(p, browser):
    base = p.call("session.attach")["revision"]
    ops = [dict(op="terrain.configure", value=dict(form="void", water="dry"))]
    impulses, origins, controls = {}, {}, {}
    cases = [(.01, 0), (1., 8), (10., -38)]
    orientations = ((0., .6, 0., .8), (.6, 0., .8, 0.))

    def body(name, origin, q, shape, centre):
        params = dict(kind="dynamic", shape=shape, centerOfMass=centre, mass=2,
                      ccd=True, canSleep=False, terrain=False, gravityScale=0)
        components = dict(Driver={}, Body=params, Transform=dict(rotation=q))
        ops.append(dict(op="create", id=name, at=origin, components=components))

    for i, (scale, z) in enumerate(cases):
        # Each solid spans 3/4 of the width at one level and 1/4 at the other.
        # One orientation is a half turn around local Z from the first.
        r = scale / 2
        shape = dict(type="compound", parts=[
            brick(-3*r, -r, r, r, r), brick(-r, r, 3*r, r, r)])
        info = p.call("geometry.compound", revision=base, items=[dict(shape=shape)])["rows"][0]
        centre = info["centroid"]
        assert math.dist(centre, [-.75*scale, .25*scale, 0]) < 1e-6
        assert math.isclose(2*info["volume"], 8*scale**3, rel_tol=1e-6)
        for sign, q, tag in zip([1, -1], orientations, ["left", "right"]):
            name = tag + str(i)
            origins[name] = [0., 0., z]
            body(name, origins[name], q, shape, centre)
            # Rotate local (-.75,1,0) to world space. A central impulse
            # should separate the pair with no change in orientation.
            impulses[name] = dict(impulse=[sign*x for x in [-.42, 2., 1.44]])
            if scale == 1.:
                ctl = tag + "Box"
                controls[ctl] = [40-sign*.14, 0., sign*.48]
                body(ctl, controls[ctl], q, dict(type="box", halfExtents=[1.5, 1, .5]), [0]*3)

    reverse = {k: dict(impulse=[-2*x for x in row["impulse"]]) for k, row in impulses.items()}
    source = ("function step(f){"
              "if(f.tick===13) return {actors:" + json.dumps(impulses) + "};"
              "if(f.tick===61) return {actors:" + json.dumps(reverse) + "};"
              "return {}}\nreturn {step}")
    ops.append(dict(op="script.set", id="game", source=source))
    revision = p.call("scene.patch", base=base, ops=ops, requestKey="author")["revision"]
    run = p.call("run.start", revision=revision, requestKey="start")["run"]
    marks = {}
    at = 0
    contacts = {}
    checks = {1:"begin", 12:"stay", 14:"end", 60:None, 107:None, 108:"begin"}
    for tick in [1, 12, 13, 14, 60, 61, 107, 108, 120]:
        step = p.call("run.step", run=run, expectedTick=at, ticks=tick-at, requestKey="t"+str(tick))
        assert step["tick"] == tick and not step.get("error"), step
        at = tick
        marks[tick] = step["digest"]
        if tick in checks:
            rows = [r for r in p.call("play.inspect", run=run)["contacts"] if r["a"] in origins]
            expected = [(f"left{i}", f"right{i}", checks[tick]) for i in range(len(cases))] if checks[tick] else []
            assert sorted((r["a"], r["b"], r["phase"]) for r in rows) == expected, rows
            if tick == 108:
                assert all(r["impulse"] > 0 for r in rows), rows
                contacts["impact"] = {r["a"]: r["impulse"] for r in rows}
            else:
                assert all(r["impulse"] == 0 for r in rows), rows
            contacts[tick] = checks[tick]
        if tick not in (12, 60):
            continue
        rows = p.call("play.actors", run=run, fields=["translation", "velocity", "angularVelocity"])["rows"]
        actors = {a["id"]: a for a in rows}
        if tick == 12:
            drift = {k: math.dist(start, actors[k]["translation"]) for k, start in origins.items()}
            broad = {k: math.dist(start, actors[k]["translation"]) for k, start in controls.items()}
            assert max(drift.values()) < 1e-5 and min(broad.values()) > .1, (drift, broad)
        if tick == 60:
            # Measure the outgoing trajectory just before the reverse impulse.
            residual = {}
            for k, start in origins.items():
                v = [j/2 for j in impulses[k]["impulse"]]
                expected = [a + b * (tick-12)/60 for a, b in zip(start, v)]
                residual[k] = math.dist(expected, actors[k]["translation"])
                assert math.dist(actors[k]["velocity"], v) < 1e-5, actors[k]
                assert math.hypot(*actors[k]["angularVelocity"]) < 1e-5, actors[k]
            assert max(residual.values()) < 1e-4, residual
            snap = p.call("run.snapshot", run=run, expectedTick=tick, requestKey="snap")["snapshot"]
    p.call("run.restore", run=run, snapshot=snap, expectedTick=at, requestKey="restore")
    final = p.call("run.step", run=run, expectedTick=60, ticks=at-60, requestKey="restep")
    assert final["digest"] == marks[at]
    report = dict(revision=revision, host=hashlib.sha256(p.binary.read_bytes()).hexdigest(),
                  contacts=contacts, restoredAt=60, scales=[s for s, _ in cases],
                  driftAt12=drift, enclosingBoxesAt12=broad,
                  displacementErrorAt60=residual, marks=marks)
    return portable_replay(p, browser, run, report)


if __name__ == "__main__":
    with fixture("release") as (project, browser):
        print(json.dumps(verify(project, browser), indent=2))
