"""Independent displacement, dry-ground, seam and mesh budget checks.

Run python3 -B tests/compound.py. The project installs the exact local
package, prepares the bodies with examples/pieces.psy and exercises the
real simulation hooks. No extra force or scripted position is supplied.
"""
import copy
import json
import math
from pieces import ROOT, prepare, prism, gb
from hydro_proof import G, RHO, CALM, conditions


def box(x, y=0., z=0., size=(1., 1., 1.)):
    v = [[x+i*size[0], y+j*size[1], z+k*size[2]]
         for i in (-.5,.5) for j in (-.5,.5) for k in (-.5,.5)]
    quads = [(0,1,3,2), (4,6,7,5), (0,4,5,1), (2,3,7,6), (0,2,6,4), (1,5,7,3)]
    return dict(type="convex", vertices=v,
                triangles=[t for i,j,k,l in quads for t in ([i,j,k],[i,k,l])])


def pair(p, key, solids, mass, pivot):
    shape = dict(type="compound", parts=solids)
    return prepare(p, key, [dict(id="raft"+str(i), mass=mass, model=i,
                                 shape=shape, centerOfMass=pivot) for i in (0,1)])


def run(p, row, sites=None, angle=0., y=0., ticks=1, sea=CALM):
    ground = -12 if sites is None else .5
    brushes = [dict(center=[x,0], radius=1.8, core=.8, add=-6.5) for x in (sites or [])]
    item = dict(id=row["id"], at=[0,y-ground,0],
                rotation=[0,0,math.sin(.5*angle),math.cos(.5*angle)],
                body=dict(row["Body"], terrain=False),
                components=copy.deepcopy(row["Extensions"]["ocean"]))
    item["components"]["Piece"].update(spin=0)
    case = dict(ticks=ticks, seed=49, gravity=[0,-G,0], entities=[item],
                terrain=dict(form="flat", water="dry", elevation=ground, brushes=brushes),
                calls=[dict(tick=1,method="configure",args=sea),
                       dict(tick=ticks,method="status",args={})])
    report = p.call("plugin.run", id="ocean", case=case)["report"]
    assert report["methods"][-1]["result"]["hulls"] == 0
    entity = report["entities"][row["id"]]
    state = entity["components"]["Piece"]
    return dict(geometry=state["geometry"], capacity=state["capacity"],
                displaced=state["displacement"], center=state["center"],
                force=state["buoyancy"], moment=state["moment"],
                sectionArea=state["sectionArea"], pose=entity["body"]["translation"],
                pre=max(t["prePhysics"]["fuel"] for t in report["hooks"]),
                post=max(t["postPhysics"]["fuel"] for t in report["hooks"]))


def pools(p):
    # The actor origin lies on dry land in every case. Two brush-defined
    # holes allow the left and right float to be wetted independently.
    rows = pair(p, "pools", [box(-3),box(3)], RHO, [0,0,0])
    result = []
    for i, row in enumerate(rows):
        for sites in ([],[-3],[3],[-3,3],[0]):
            actual = run(p, row, sites)
            dv = .5*sum(x!=0 for x in sites)
            force = dv*G*RHO
            arm = sum(sites)
            assert actual["geometry"] == 11+i
            assert abs(actual["capacity"]-2.) < 1e-5
            assert abs(actual["displaced"]-dv) < 1e-5
            assert math.dist(actual["force"], [0,force,0]) < .03
            assert math.dist(actual["moment"], [0,0,arm*force]) < .08
            if dv:
                assert math.dist(actual["center"], [arm,-.25,0]) < 1e-5
            result.append(dict(sites=sites, **actual))
    # A prepared shape cannot silently fall back to a solid enclosing box.
    broken = copy.deepcopy(rows[1])
    del broken["Extensions"]["ocean"]["PieceParts"]
    rejected = run(p, broken)
    assert rejected["geometry"] == 10 and rejected["displaced"] == 0
    return result


def seam(p):
    # The rectangular solid is split off-centre across a shared face. Its
    # total capacity, first moment and pressure must be independent of the seam.
    parts = [box(-.625,size=(.75,2.,1.)),box(.375,size=(1.25,2.,1.))]
    rows = pair(p,"seam",parts,2*RHO,[.13,-.06,.2])
    angle = math.radians(22)
    slope = math.tan(angle)
    c,s = math.cos(angle),math.sin(angle)
    x,y = -slope/3,(slope*slope/3-1)/2
    center = [x*c-y*s,y*c+x*s,0]
    force = 2*G*RHO
    moment = [.2*force,0,(center[0]-(.13*c+.06*s))*force]
    results = []
    for i,row in enumerate(rows):
        actual = run(p,row,angle=angle)
        assert actual["geometry"] == 11+i
        assert abs(actual["displaced"]-2) < 1e-5
        assert abs(actual["capacity"]-4) < 1e-5
        assert abs(actual["sectionArea"]-2/c) < 1e-5
        assert math.dist(actual["center"],center) < 3e-6
        assert math.dist(actual["force"],[0,force,0]) < .05
        assert math.dist(actual["moment"],moment) < .1
        results.append(actual)
    return results


def extreme(p):
    # One case saturates vertices and triangles, another the part count.
    tests = []
    for count,sides in ((4,32),(16,8)):
        parts = []
        for j in range(count):
            solid = prism(sides,.31,.35,.29)
            for v in solid["vertices"]:
                v[0] += (j%4-1.5)*.94
                v[2] += (j//4-(count//4-1)/2)*1.05
            parts.append(solid)
        rows = pair(p,"parts"+str(count),parts,344*count,[0,-.08,0])
        for i,row in enumerate(rows):
            result = run(p,row)
            assert result["geometry"] == 11+i
            assert abs(result["capacity"]-row["volume"]) < 1e-5
            assert abs(result["displaced"]-.5*row["volume"]) < 1e-5
            assert result["pre"] < 2900000
            tests.append(dict(parts=count, triangles=row["triangles"], **result))
    return tests


def inclined(p):
    # Bake two different frames into the public compound shape. These really
    # are boxes, so the equivalent prisms should coincide exactly. Quarter
    # turns and tilted waves exercise full, central, edge and corner cuts.
    parts = []
    for j,z in enumerate((-1.1,1.1)):
        c,s = math.cos((-.52,.39)[j]), math.sin((-.52,.39)[j])
        shape = box(0,size=(2.6,.54,.75))
        shape["vertices"] = [[c*x-s*y,.1*j+s*x+c*y,z+w] for x,y,w in shape["vertices"]]
        parts.append(shape)
    rows = pair(p,"inclined",parts,1660.,[.08,-.2,.06])
    proxy = rows[1]["Extensions"]["ocean"]["PieceParts"]
    assert all(abs(q[3]) < .995 for q in proxy["orientations"][:2])
    water = conditions(wind=[-7.,1.3],swellA=[.7,.23,.28,9.],swellB=[.2,.8,.14,6.3],
                       current=[-.3,.15],seed=928)
    results = []
    for j in range(18):
        a = 2*math.pi*(j+.25)/18
        y = .32*math.sin(3*a)+.02
        trial = [run(p,r,angle=a,y=y,sea=water) for r in rows]
        base, prepared = trial
        assert [b["geometry"] for b in trial] == [11,12]
        volume = abs(base["displaced"] - prepared["displaced"])
        center = math.dist(base["center"], prepared["center"]) if base["displaced"]>1e-5 else 0
        section = abs(base["sectionArea"] - prepared["sectionArea"])
        assert volume < 1e-5 and center < .0001 and section < .0001, (trial,volume,center,section)
        results.append(dict(bodyAngle=a,y=y,volume=volume,center=center,section=section,
                            exactPre=base["pre"],preparedPre=prepared["pre"]))
    return results


def incomplete(p):
    rows = pair(p,"validate",[box(-3),box(3)],RHO,[0,0,0])
    result = {}
    for key in ("wrongCount","missingSize","missingVolume","badCentroid","disabled"):
        target = copy.deepcopy(rows[1])
        fields = target["Extensions"]["ocean"]["PieceParts"]
        if key == "wrongCount":
            fields["count"] = 1
        if key == "missingSize":
            fields["halfExtents"][1] = [0,0,0]
        if key == "missingVolume":
            fields["columns"][1][3] = 0
        if key == "badCentroid":
            fields["columns"][1][0] = 1400
        if key == "disabled":
            target["Body"]["enabled"] = False
        q = run(p,target)
        assert q["geometry"] == (0 if key=="disabled" else 10)
        assert q["capacity"] == q["displaced"] == 0
        assert q["moment"] == q["force"] == [0,0,0]
        result[key] = q
    # Hand-authored, axis-aligned proxies may omit the rotation array.
    r = copy.deepcopy(rows[1])
    del r["Extensions"]["ocean"]["PieceParts"]["orientations"]
    q = run(p,r)
    assert q["geometry"] == 12 and abs(q["displaced"]-1) < 1e-5
    result["identityDefault"] = q
    return result



if __name__ == "__main__":
    with gb.sandbox() as p:
        rel = p.call("plugin.package.inspect", path=str(ROOT))["release"]
        p.call("plugin.package.install", base=p.base, id="ocean", path=str(ROOT),
               version=rel["version"], sha256=rel["sha256"], allow={"ocean":rel["permissions"]},
               requestKey="install")
        bindings=p.call("plugin.inspect", id="ocean", sdk="typescript")["host"]["simulation"]["files"]["extensions.d.ts"]
        assert (ROOT/"ocean.d.ts").read_bytes()==bindings.encode()
        assert '"PieceParts"' in bindings and '"surface"' in bindings
        print(json.dumps(dict(lock=rel["sha256"], types=gb.sha(bindings.encode()),
                              pools=pools(p), seam=seam(p), validation=incomplete(p), waves=inclined(p),
                              limits=extreme(p)), indent=2))
