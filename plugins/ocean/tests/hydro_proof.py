"""Quantitative flotation checks on the installed Ocean guest, via plugin.run.

Run with python3 -B tests/hydro_proof.py. No actor controller, custom engine
build, pose updates, or GPU feedback is involved. Distances are metres.
"""
import json
import math

from support import conditions, project

G = 9.81
RHO = 1025
CALM = conditions(wind=[0, 0], current=[0, 0], swellA=[0, 0, 0, 10], swellB=[0, 0, 0, 10])
# A second shape with unequal port and starboard sections, two low sealed
# bow compartments and only eight active columns. Not the built-in profile.
COLUMNS = [
    [-1.6, -0.8, -0.72, 1.40], [-1.6, -0.8, 0.72, 1.52],
    [0, -1, -0.88, 1.95], [0, -1, 0.88, 1.80],
    [1.25, -0.85, -0.57, 1.30], [1.25, -0.75, 0.63, 1.20],
    [2.2, -0.6, -0.22, 0.54], [2.2, -0.6, 0.22, 0.40],
] + [[0] * 4] * 4
HEIGHTS = [1.5, 1.4, 1.7, 1.3, 1.3, 1.0, 0.55, 0.5, 0, 0, 0, 0]


def craft(name="packet", z=0, y=0, mass=138000, dims=(8, 3, 2.5),
          hull=None, tilt=0, axis=0, **body):
    angle = math.radians(tilt) / 2
    rotation = [0, 0, 0, math.cos(angle)]
    rotation[axis] = math.sin(angle)
    return dict(id=name, at=[0, 12 + y, z], rotation=rotation, components={"Hull": hull or {}},
                body=dict(mass=mass, terrain=False, canSleep=False, buoyancy=0,
                          shape={"type": "box", "halfExtents": dims}, **body))


def skiff(name="skiff", mass=8800, **kw):
    return craft(name, mass=mass, dims=(2.75, 1, 1.1),
                 hull=dict(columns=COLUMNS, heights=HEIGHTS, ballast=0.38), **kw)


def probe(p, ticks, *boats, sea=CALM, terrain=-12):
    calls = [dict(tick=1, method="configure", args=sea)]
    if ticks > 1:
        calls.append(dict(tick=2, method="status", args={}))
    case = dict(ticks=ticks, seed=11, gravity=[0, -G, 0], entities=boats, calls=calls,
                terrain=dict(form="flat", elevation=terrain, water="dry"))
    r = p.call("plugin.run", id="ocean", case=case)["report"]
    assert r["tick"] == ticks and r["channels"]["sea"]["tick"] == ticks
    if ticks > 1:
        assert r["methods"][1]["result"]["hulls"] == len(boats)
    return r


def measurements(r, name="packet"):
    e = r["entities"][name]
    return e["body"], e["components"]["Hull"]


def check_pressure(p):
    # Independent static integration. Low caps affect both displacement and
    # its centroid. The observed net torque must have the appropriate signs.
    b, h = measurements(probe(p, 1, skiff()), "skiff")
    depth = [min(-row[1], cap) for row, cap in zip(COLUMNS, HEIGHTS)]
    dv = [row[3] * d for row, d in zip(COLUMNS, depth)]
    volume = sum(dv)
    mid = [(x, y + 0.5*d, z) for (x, y, z, _), d in zip(COLUMNS, depth)]
    center = [sum(c[i]*v for c, v in zip(mid, dv)) / volume for i in range(3)]
    load = [RHO * G * v for v in dv]
    assert abs(h["displacement"] - volume) < 1e-5
    assert math.dist(h["center"], center) < 1e-5
    assert math.dist(h["load"], load) < 0.05
    assert abs(h["buoyancy"][1] - sum(load)) < 0.05
    assert h["moment"][0] > 1000 and h["moment"][2] < -1000
    assert b["angularVelocity"][0] > 0 > b["angularVelocity"][2]
    assert abs(b["velocity"][1] - (sum(load)/8800-G)/60) < 2e-6
    return dict(volume=volume, measured=h["displacement"], center=h["center"],
                moment=h["moment"], loadErrorN=math.dist(h["load"], load))


def check_flotation(p):
    r = probe(p, 600, skiff("light", mass=6400, z=-30),
              skiff("heavy", mass=10600, z=-15), craft(tilt=25),
              craft("pitched", z=15, tilt=-16, axis=2))
    positions = {}
    masses = {"light": 6400, "heavy": 10600, "packet": 138000, "pitched": 138000}
    for k, mass in masses.items():
        b, h = measurements(r, k)
        assert abs(h["displacement"]*RHO/mass - 1) < 0.001
        assert abs(b["velocity"][1]) < 0.002 and math.hypot(*b["angularVelocity"]) < 0.015
        # Local +Y dot world up measures combined heel and trim, ignoring yaw.
        x, _, z, _ = b["rotation"]
        tilt = math.degrees(math.acos(min(1, 1-2*(x*x + z*z))))
        positions[k] = dict(massKg=mass, height=b["translation"][1],
                            volume=h["displacement"], tiltDeg=tilt)
    assert positions["light"]["height"] - positions["heavy"]["height"] > 0.4
    assert 0.5 < positions["light"]["tiltDeg"] < 4  # real asymmetric resting list
    assert positions["packet"]["tiltDeg"] < 1 and positions["pitched"]["tiltDeg"] < 1
    return dict(ticks=r["tick"], bodies=positions, fuel=r["fuel"])


def check_flow(p):
    # Holding relative flow constant must preserve forces in both frames.
    v = [7, -0.6, 1.2]
    boost = [2, -1.75]
    b, h = measurements(probe(p, 1, craft(velocity=v)))
    _, shifted = measurements(probe(p, 1, craft(velocity=[v[0]+boost[0], v[1], v[2]+boost[1]]),
                                    sea=dict(CALM, current=boost)))
    for key in ("dragForce", "liftForce", "moment"):
        assert math.dist(h[key], shifted[key]) < 0.1
    lift, drag = h["liftForce"], h["dragForce"]
    assert lift[1] > 10000 and lift[2] < -50000
    assert abs(sum(a*u for a, u in zip(lift, v))) < 0.1
    assert sum(a*u for a, u in zip(drag, v)) < 0
    net = [d + l + f for d, l, f in zip(drag, lift, h["buoyancy"])]
    predicted = [u + (f/138000 + g)/60 for u, f, g in zip(v, net, [0, -G, 0])]
    assert math.dist(predicted, b["velocity"]) < 3e-6
    _, no_lift = measurements(probe(p, 1, craft(velocity=v, hull={"lift": [0, 0]})))
    assert no_lift["liftForce"] == [0, 0, 0]
    r = probe(p, 600, craft(), craft("matched", z=25, velocity=[0, 0, 2]),
              sea=dict(CALM, current=[0, 2]))
    drift, _ = measurements(r)
    matched, matching_hull = measurements(r, "matched")
    assert 9 < drift["translation"][2] < 14 and 1 < drift["velocity"][2] < 2
    assert abs(matched["velocity"][2] - 2) < 0.001
    assert abs(matching_hull["dragForce"][2]) < 5
    return dict(liftN=lift, dragN=drag, current=2, drift10s=drift["translation"][2],
                endSpeed=drift["velocity"][2], matchedSpeed=matched["velocity"][2])


def check_contact(p):
    # Same kinematic trajectory, different emissions. Only a partly immersed
    # source should change the channel hash when its wake is disabled.
    channels = {}
    for key, y, active in [("dry", 6, False), ("surface", 0, True), ("deep", -6, False)]:
        hashes = []
        for gain in (0, 1):
            r = probe(p, 30, craft(y=y, kind="kinematic", velocity=[6, 0, 0],
                                   hull={"wake": gain}))
            b, h = measurements(r)
            assert math.dist(b["translation"], [3, y, 0]) < 0.001
            assert h["buoyancy"] == [0, 0, 0] and h["moment"] == [0, 0, 0]
            hashes.append(r["channels"]["sea"]["revision"])
        channels[key] = hashes[0] != hashes[1]
        assert channels[key] == active
    # A waterline below solid terrain must not contribute force.
    b, h = measurements(probe(p, 1, craft(y=-12), terrain=2))
    assert h["displacement"] == 0 and abs(b["velocity"][1]+G/60) < 2e-6
    return dict(wakeAffectsChannel=channels, dryVerticalSpeed=b["velocity"][1])


def check_stability(p):
    # Highly under-resolved waterplane stiffness plus a separate drop test.
    r = probe(p, 600, craft("tiny", dims=(0.25, 0.08, 0.1), y=0.1, mass=0.03, tilt=12),
              craft("drop", z=20, y=6, velocity=[0, -4, 0]))
    tiny, small_hull = measurements(r, "tiny")
    drop, _ = measurements(r, "drop")
    assert 0.07 < tiny["translation"][1] < 0.08
    assert abs(tiny["velocity"][1]) < 0.01 and math.hypot(*tiny["angularVelocity"]) < 0.05
    assert abs(small_hull["displacement"]*RHO - 0.03) < 0.002
    assert abs(drop["translation"][1]) < 0.01 and abs(drop["velocity"][1]) < 0.01
    # A hard entry by a vessel at the maximum supported mass exercises the
    # action range. The SDK rejects components exceeding 1e8 N or N·m.
    vessel = craft(mass=1e6, tilt=25, velocity=[45, -30, 3],
                   angularVelocity=[0.1, 0.5, 0.7], dims=[18, 5, 4])
    first, h = measurements(probe(p, 1, vessel, sea=conditions()))
    net = [sum(v) for v in zip(h["buoyancy"], h["dragForce"], h["liftForce"])]
    assert 1e7 < net[1] <= 1e8 and max(map(abs, h["moment"])) <= 1e8
    assert abs(first["velocity"][1] + 30 - (net[1]/1e6-G)/60) < 1e-5
    final, _ = measurements(probe(p, 120, vessel, sea=conditions()))
    assert abs(final["velocity"][1]) < 20 and math.hypot(*final["angularVelocity"]) < 3
    return dict(tinyHeight=tiny["translation"][1], tinySpin=tiny["angularVelocity"],
                dropHeight=drop["translation"][1], dropSpeed=drop["velocity"][1],
                impactLoadN=net, impactSpeedAfter2s=final["velocity"][1])


def check_waves(p):
    sea = conditions(current=[0, 0])
    series = []
    for tick in (30, 60, 120, 180, 240):
        r = probe(p, tick, craft(), sea=sea)
        b, h = measurements(r)
        assert 0 < h["immersion"] < 1
        assert math.hypot(*b["angularVelocity"]) < 2 and abs(b["translation"][1]) < 8
        series.append(dict(tick=tick, height=b["translation"][1],
                           rotation=b["rotation"], spin=b["angularVelocity"]))
    assert max(row["height"] for row in series) - min(row["height"] for row in series) > 0.25
    assert max(math.hypot(*row["spin"]) for row in series) > 0.03
    assert r == probe(p, 240, craft(), sea=sea)
    calm, _ = measurements(probe(p, 240, craft()))
    assert abs(calm["translation"][1]) < 0.001 and math.hypot(*calm["angularVelocity"]) < 0.001
    return dict(samples=series, digest=r["digest"], fuel=r["fuel"],
                calmHeight=calm["translation"][1])


def check_mount(p):
    # Physically identical boxes. Rotate the first actor and change only the
    # hull/body frame convention on the second.
    x = craft(dims=(8,3,2.5),tilt=90,axis=1,velocity=[0,0,-3])
    z = craft(dims=(2.5,3,8),hull=dict(bowMinusZ=True),velocity=[0,0,-3])
    a, h = measurements(probe(p,90,x,sea=conditions()))
    b, k = measurements(probe(p,90,z,sea=conditions()))
    motion = {key:math.dist(a[key],b[key]) for key in ("translation","velocity","angularVelocity")}
    forces = {key:math.dist(h[key],k[key]) for key in ("load","dragForce","liftForce")}
    assert max(motion.values()) < 1e-4 and max(forces.values()) < 4
    return dict(tick=90,motionError=motion,forceErrorN=forces)


def run(p):
    return dict(mount=check_mount(p), pressure=check_pressure(p), flotation=check_flotation(p), flow=check_flow(p),
                contact=check_contact(p), stability=check_stability(p), waves=check_waves(p))


if __name__ == "__main__":
    with project() as installed:
        print(json.dumps(run(installed), sort_keys=True))
