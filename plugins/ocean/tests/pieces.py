"""Exercise floating solids through an installed Ocean package and the public ABI.

Run python3 -B tests/pieces.py. The theoretical references are the centroid
of a similar tetrahedron and analytic integration of a tilted rectangular
block. The load test intentionally reaches a per-hook fuel refusal on a
fully detailed 32-body scene, then explicitly prepares the cheaper model.
"""
import json
import math
from pathlib import Path

from hydro_proof import G, RHO, CALM, probe
from support import guestbuild as gb

ROOT = Path(__file__).resolve().parents[1]
PREPARE = (ROOT / "examples/pieces.psy").read_text()


def prism(n, a, b, c):
    vertices = [[a*math.cos(j*math.tau/n), y, c*math.sin(j*math.tau/n)]
                for y in (-b, b) for j in range(n)]
    triangles = []
    for i in range(1, n - 1):
        triangles.extend([[0, i, i+1], [n, n+i+1, n+i]])
    for i in range(n):
        j = (i+1) % n
        triangles.extend([[i, n+i, n+j], [i, n+j, j]])
    return dict(type="convex", vertices=vertices, triangles=triangles)


def prepare(p, key, parts):
    return p.call("script.run", source=PREPARE, input={"pieces": parts},
                  requestKey=key)["result"]["pieces"]


def actor(row, y=0.):
    return dict(id=row["id"], at=[0, 12+y, 0], body=dict(row["Body"], terrain=False),
                components=row["Extensions"]["ocean"])


def assess(p, item, volume, center, pivot, status):
    result = probe(p, 1, item)
    e = result["entities"][item["id"]]
    s = e["components"][next(iter(item["components"]))]
    f = G * RHO * volume
    m = [-(center[2]-pivot[2])*f, 0, (center[0]-pivot[0])*f]
    error = dict(volume=abs(s["displacement"]-volume), center=math.dist(center, s["center"]),
                 force=abs(s["buoyancy"][1]-f), moment=math.dist(s["moment"], m))
    assert s["geometry"] == status and error["volume"] < 1e-5
    assert error["center"] < 2e-6 and error["force"] < .04 and error["moment"] < .06
    return error


def tetra(p):
    shape = dict(type="convex", vertices=[[0,0,0], [2,0,0], [0,3,0], [0,0,4]],
                 triangles=[[0,2,1], [0,1,3], [0,3,2], [1,2,3]])
    com = [.64, .9, .75]
    row = prepare(p, "tetra", [dict(id="cargo", shape=shape, mass=3600, centerOfMass=com)])[0]
    t = .25
    part = actor(row, -3*t)
    part["components"]["Piece"].update(spin=0)
    total, upper = 4., 4*(1-t)**3
    center = [(full*total-dry*upper)/(total-upper) for full, dry in zip(
              [.5, .75-3*t, 1], [.5*(1-t), .75*(1-t), 1-t])]
    pivot = [com[0], com[1]-3*t, com[2]]
    exact = assess(p, part, total-upper, center, pivot, 2)
    part["components"] = {"Hull": {"spin": 0}}
    return dict(piece=exact, hull=assess(p, part, total-upper, center, pivot, 2))


def tilted(p):
    # Rectangular solid with a fully cut oblique waterplane.
    a, b, c = .8, 1.1, .55
    vertices = [[a*i, b*j, c*k] for i in (-1,1) for j in (-1,1) for k in (-1,1)]
    faces = [(0,1,3,2), (4,6,7,5), (0,4,5,1), (2,3,7,6), (0,2,6,4), (1,5,7,3)]
    shape = dict(type="convex", vertices=vertices,
                 triangles=[t for i,j,k,l in faces for t in ([i,j,k],[i,k,l])])
    parts = prepare(p, "tilted", [dict(id="case"+str(i), shape=shape, mass=2500, model=i)
                                  for i in (0,1)])
    angle = math.radians(32)
    d = math.tan(angle)
    x = -d*a*a/(3*b)
    y = (d*d*a*a/3-b*b)/(2*b)
    center = [x*math.cos(angle)-y*math.sin(angle), y*math.cos(angle)+x*math.sin(angle), 0]
    errors = []
    for j, row in enumerate(parts):
        piece = actor(row)
        piece["components"]["Piece"]["spin"] = 0
        piece["rotation"] = [0, 0, math.sin(angle/2), math.cos(angle/2)]
        errors.append(assess(p, piece, 4*a*b*c, center, [0]*3, [2,8][j]))
    return errors

def load(p):
    rows = []
    for sides, model, active in ((6,0,3), (6,0,32), (32,0,32), (32,1,32)):
        shape = prism(sides, .41, .32, .43)
        parts = prepare(p, f"cases-{sides}-{model}-{active}", [
            dict(id="p"+str(i), mass=234, shape=shape, enabled=i<active, model=model)
            for i in range(32)])
        actors = [actor(row, -1.5) for row in parts]
        for i, item in enumerate(actors):
            item["at"][0] = 2*(i % 8)-7
            item["at"][2] = 2*(i // 8)-3
            item["body"].update(velocity=[-.1, .05, .13], angularVelocity=[.02, .03, .04])
        detail = dict(sides=sides, active=active, model=model)
        try:
            case = dict(ticks=12, seed=11, gravity=[0, -G, 0], entities=actors,
                        terrain=dict(form="flat", elevation=-12, water="dry"),
                        calls=[dict(tick=1, method="configure", args=CALM),
                               dict(tick=12, method="status", args={})])
            r = p.call("plugin.run", id="ocean", case=case)["report"]
            assert r["methods"][1]["result"]["hulls"] == 0
        except RuntimeError as exc:
            assert model == 0 and sides == 32 and "fuel" in str(exc)
            rows.append(dict(detail, refusal=str(exc)))
            continue
        payload = [r["entities"][row["id"]] for row in parts]
        status = [e["components"]["Piece"]["geometry"] for e in payload]
        assert status == [8 if model else 2]*active+[0]*(32-active)
        errors = [abs(e["components"]["Piece"]["displacement"]-row["volume"])
                  for e, row in zip(payload[:active], parts)]
        assert max(errors) < 1e-5
        assert all(e["body"]["velocity"][1] > .05 for e in payload[:active])
        rows.append(dict(detail, peakM3=max(errors), ticks=r["tick"],
                         pre=max(h["prePhysics"]["fuel"] for h in r["hooks"]),
                         post=max(h["postPhysics"]["fuel"] for h in r["hooks"])))
    return rows


if __name__ == "__main__":
    with gb.sandbox() as p:
        rel = p.call("plugin.package.inspect", path=str(ROOT))["release"]
        p.call("plugin.package.install", base=p.base, id="ocean", path=str(ROOT),
               version=rel["version"], sha256=rel["sha256"], allow={"ocean":rel["permissions"]},
               requestKey="install")
        print(json.dumps(dict(lock=rel["sha256"], tetra=tetra(p), inclined=tilted(p),
                              dynamic=load(p)), indent=2))

