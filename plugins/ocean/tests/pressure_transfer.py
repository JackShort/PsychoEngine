"""Integrate the public water field independently at the prior skiff pose.

Trigger one passing source, a passive receiver and no scripted forces.
The receiver does not emit, so the public water samples at its twelve
columns are unmasked. Water contact uses the previous committed tick.
"""
import json
import math

from hydro_proof import CALM, RHO, craft, measurements, project

LENGTH, HEIGHT, BEAM = 2., .7, .8
WIDTHS = [.66, .80, .91, .83, .64, .34]
KEEL = [.60, .84, .95, .94, .76, .49]
COLUMNS = [((i / 3 - 5 / 6 + .088545226) * LENGTH, -HEIGHT * KEEL[i],
            side * BEAM * w * .57735026, LENGTH * BEAM * w / 3, HEIGHT * (1 + KEEL[i]))
           for i, w in enumerate(WIDTHS) for side in (-1, 1)]
MASS = RHO * sum(-k * area for _, k, _, area, _ in COLUMNS)


def rotate(q, x, y, z):
    a, b, c, w = q
    i, j, k = b*z-c*y+w*x, c*x-a*z+w*y, a*y-b*x+w*z
    return [x+2*(b*k-c*j), y+2*(c*i-a*k), z+2*(a*j-b*i)]


def test_case(p, tick, speed, z, current, probes=(), emit=True):
    source = craft("tow", kind="kinematic", velocity=[speed + current, 0, 0],
                   hull={"wake": 1 if emit else 0})
    source["at"][0] = -18 if speed > 0 else 18
    target = craft("watch", z=z, mass=MASS, dims=[LENGTH, HEIGHT, BEAM],
                   hull={"wake": 0}, velocity=[current, 0, 0])
    calls = [dict(tick=1, method="configure", args=dict(CALM, current=[current, 0]))]
    calls += [dict(tick=tick, method="sample", args=dict(point=r)) for r in probes]
    case = dict(ticks=tick, seed=717, entities=[source, target], calls=calls, gravity=[0, -9.81, 0],
                terrain=dict(form="flat", water="dry", elevation=-12))
    r = p.call("plugin.run", id="ocean", case=case)["report"]
    b, h = measurements(r, "watch")
    return b, h, [m["result"] for m in r["methods"] if m["method"] == "sample"]


def measure(p, tick, speed=10., gap=4.15, current=0.):
    body, _, _ = test_case(p, tick - 1, speed, gap, current)
    pose = body["rotation"]
    axis = rotate(pose, 0, 1, 0)
    points = []
    for x, keel, z, _, span in COLUMNS:
        offset = rotate(pose, x, keel + span * .5, z)
        points.append([a + b for a, b in zip(body["translation"], offset)])
    now, observed, water = test_case(p, tick, speed, gap, current, points)
    loads = []
    for (_, _, _, area, span), point, q in zip(COLUMNS, points, water):
        n = q["normal"]
        alignment = sum(a * b for a, b in zip(axis, n))
        assert alignment > .1 and q["wet"]
        wet = min(span, max(0., span * .5 + (q["height"] - point[1]) * n[1] / alignment))
        loads.append(wet * area * RHO * 9.81)
    assert len(loads) == 12
    return dict(tick=tick, speed=speed, z=gap, current=current, height=now["translation"][1],
                loadErrorN=math.dist(observed["load"], loads),
                buoyancyErrorN=abs(observed["buoyancy"][1] - sum(loads)))


if __name__ == "__main__":
    with project() as installed:
        muted = test_case(installed, 132, 10, 4.15, 0, emit=False)[0]
        assert abs(muted["translation"][1]) < 1.e-5
        samples = [measure(installed, tick, **opts)
                   for opts in ({}, dict(gap=-4.15), dict(speed=-10.), dict(current=1.5))
                   for tick in [72, 93, 112, 123, 150, 187, 219, 258]]
        assert max(abs(s["height"]) for s in samples) > .15
        assert max(s["loadErrorN"] for s in samples) < .02
        assert max(s["buoyancyErrorN"] for s in samples) < .03
        print(json.dumps(samples, indent=2, allow_nan=False))
