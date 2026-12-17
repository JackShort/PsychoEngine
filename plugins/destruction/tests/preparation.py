"""Geometry, provenance, determinism, repair, stability and failure proofs."""
from pathlib import Path
import copy
import json
import math
import sys

HERE=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(HERE/"author"))
import recipe
from solid import (Problem,box,validate,moments,flat,sub,area_vector,length,unit,edges,
                   cross,dot,plus,scale,pkey,digest)
from bonds import PRESETS,response


def expect(code,fn,*args,**kwargs):
    try:
        fn(*args,**kwargs)
        raise AssertionError(f"Expected {code}")
    except Problem as e:
        assert code==e.diagnostic["code"], e.diagnostic
        return e.diagnostic


def patterns():
    yield dict(pattern="uniform",count=11,minVolume=.02)
    yield dict(pattern="clustered",count=9,centres=[[-.3,.1,.05]],spread=.18)
    yield dict(pattern="directional",count=13,grain=[1,0,0],elongation=4)
    yield dict(pattern="masonry",width=.5,courseHeight=.25,variation=.68)
    yield dict(pattern="custom",sites=[[-.42,.33,0],[.2,.1,-.09],[.2,-.1,.05]])
    yield dict(pattern="custom",planes=[dict(normal=[0,1,0]),dict(normal=[1,0,0],region="rootb")])
    yield dict(pattern="planar",spacing=.3,grain=[1,.2,0])
    yield dict(pattern="radial",divisions=7,rings=[.18,.37],variation=.8)
    yield dict(pattern="radial",divisions=6,rings=[.21],thickness=.175)
    yield dict(pattern="existing")


def raw(faces):
    rows=[(f,tri) for f in faces for tri in f.triangles()]
    corners=[c for f,tri in rows for c in tri]
    return dict(kind="mesh",positions=[c.p for c in corners],
                triangles=[[i*3+k for k in range(3)] for i in range(len(rows))],
                materials=[f.material for f,tri in rows],
                normals=[c.normal for c in corners],uv=[c.uv for c in corners])


def ring():
    """A mesh with one through opening. Front and back contain four strips."""
    outer=[(-1.,-1.),(1.,-1.),(1.,1.),(-1.,1.)]
    inner=[(.31*x,.43*y) for x,y in outer]
    def at(seq,z):
        return [(x,y,z) for x,y in seq]
    a,b,c,d=at(outer,.1),at(inner,.1),at(outer,-.1),at(inner,-.1)
    faces=[]
    for i in range(4):
        j=(i+1)%4
        faces.extend([flat([a[i],a[j],b[j],b[i]],"front","front"),
                      flat([c[j],c[i],d[i],d[j]],"back","back"),
                      flat([a[j],a[i],c[i],c[j]],"wall","wall"),
                      flat([b[i],b[j],d[j],d[i]],"reveal","reveal")])
    return faces


def graph(a):
    area=0
    for region in a["regions"].values():
        for piece in region["pieces"].values():
            for face in recipe.load_faces(piece):
                if face.section:
                    area+=face.area()
    bonded=sum(b["area"] for b in a["bonds"] if b["section"])
    assert abs(area*.5-bonded)<1.e-6,(area,bonded)
    assert all(b["area"]>1.e-10 for b in a["bonds"])
    for p in a["parts"].values():
        info=p["physics"]
        assert info["closed"] and info["shells"]==1
        matrix=info["inertia"]
        for v,value in zip(zip(*info["axes"]),info["principal"]):
            test=tuple(dot(row,v) for row in matrix)
            assert math.dist(test,scale(v,value))<1.e-8
    return bonded
def pattern_test(seed):
    rows=[]
    mesh=raw(box([2,1,.35],material="tiles"))
    mesh["provenance"]=dict(asset="panel",revision="7e91",rights=dict(distribute=False))
    for p in patterns():
        entered=dict(id="panel",source=mesh,fracture=dict(**p,seed=seed),
                     material="glass",interior=dict(material="frost",texelsPerMetre=128))
        original=digest(entered)
        a,report=recipe.prepare(entered)
        second,again=recipe.prepare(json.loads(json.dumps(entered)))
        cached,refresh=recipe.prepare(entered,json.loads(json.dumps(a)))
        assert cached["hash"]==a["hash"]==second["hash"]
        assert report==again and refresh["changes"]==dict(reused=["panel"],rebuilt=[])
        assert original==digest(entered)
        assert a["regions"]["panel"]["provenance"]==mesh["provenance"]
        area=graph(a)
        assert abs(report["volume"]["panel"]["relativeLoss"])<1.e-6
        assert math.isclose(report["massKg"],.7*PRESETS["glass"]["density"],rel_tol=1.e-7)
        if p["pattern"]=="radial":
            assert len(a["bonds"])==(35 if p["divisions"]==7 else 48)
        for part in a["parts"].values():
            for tri in part["mesh"]["triangles"]:
                assert tri["material"]==("frost" if tri["section"] else "tiles")
                if not tri["section"]:
                    expected=mesh["triangles"][int(tri["source"][10:-1])]
                    n=mesh["normals"][expected[0]]
                    for k in tri["indices"]:
                        vertex=part["mesh"]["vertices"][k]
                        assert math.dist(vertex["normal"],n)<1.e-6
                        from solid import basis
                        point=plus(vertex["position"],part["physics"]["pivot"])
                        uv=[dot(point,t) for t in basis(n)]
                        assert math.dist(vertex["uv"],uv)<1.e-7
        rows.append(dict(seed=seed,pattern=p,hash=a["hash"],pieces=len(a["parts"]),
                         bonds=len(a["bonds"]),areaM2=area,
                         relativeLoss=report["volume"]["panel"]["relativeLoss"]))
    return rows


def openings():
    source=raw(ring())
    a,report=recipe.prepare(dict(id="frame",source=source,fracture=dict(pattern="planar",
                                   planes=[dict(normal=[0,0,1])])))
    area=graph(a)
    assert abs(area-(4-.62*.86))<1.e-7
    for p in a["parts"].values():
        for tri in p["mesh"]["triangles"]:
            if tri["section"]:
                points=[plus(p["mesh"]["vertices"][k]["position"],p["physics"]["pivot"])
                        for k in tri["indices"]]
                # The four strips of the opening must remain empty.
                assert any(min(s*x[j] for x in points)>=r-1.e-8
                           for s in [-1,1] for j,r in enumerate([.31,.43]))
    thin=raw([flat([(-1.,-1.,.1),(1.,-1.,.1),(1.,1.,.1),(-1.,1.,.1)],"sheet","pane")])
    req=dict(id="pane",source=thin)
    bad=expect("geometry.open",recipe.prepare,req)
    assert bad["boundaryEdges"]==4
    sheet,plan=recipe.prepare(dict(req,thickness=.012))
    assert abs(sheet["intact"]["volume"]-.048)<1.e-10 and plan["repairs"]
    malformed=copy.deepcopy(thin)
    malformed["triangles"][1][1]=malformed["triangles"][1][0]
    expect("face.degenerate",recipe.prepare,dict(req,source=malformed))
    malformed=copy.deepcopy(thin)
    malformed["materials"][0]=None
    expect("material.missing",recipe.prepare,dict(req,source=malformed))
    return dict(sectionM2=area,openM2=4-area,diagnostic=bad,repair=plan["repairs"])
def revisions():
    beam=dict(kind="box",size=[1,1,.5],material="beam")
    items=[dict(id=x,source=beam,transform=dict(translation=[i,0,0])) for i,x in enumerate("abc")]
    req=dict(id="arch",regions=items,clusters=[dict(id="pair",members=["a","b"],
             properties=dict(density=1400,friction=.47))],anchors=[dict(group="a")],
             joins=[dict(id="hinge",first="a",second="b",centre=[.5,0,0],normal=[1,0,0],area=.5)],
             edits=dict(hinge=dict(material="metal",properties=dict(resistance=.7))))
    a,r=recipe.prepare(req)
    assert len(a["bonds"])==1 and a["bonds"][0]["response"]["origin"]["resistance"]=="connection/hinge"
    assert a["clusters"]["pair"]["physics"]["mass"]==1400
    assert a["parts"]["b"]["profile"]["origin"]["friction"]=="cluster/pair"
    updated=dict(req,regions=items[:2]+[dict(items[2],fracture=dict(pattern="uniform",count=5))],
                 joins=[])
    b,delta=recipe.prepare(updated,a)
    assert delta["changes"]==dict(rebuilt=["c"],reused=["a","b"])
    assert b["parts"]["b"]==a["parts"]["b"] and delta["orphaned"]==["hinge"]
    expect("cluster.cycle",recipe.prepare,dict(req,clusters=[dict(id="group",members=["group"])]))
    expect("anchor.conflict",recipe.prepare,dict(req,anchors=[dict(group="a"),dict(group="pair")]))
    expect("asset.digest",recipe.prepare,req,dict(a,id="other"))
    expect("join.parts",recipe.prepare,dict(req,joins=[dict(req["joins"][0],first="unborn")]))
    for preset in PRESETS:
        assert response(preset)["values"]==PRESETS[preset]
    return delta
def main():
    import argparse
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("output",type=Path)
    args.add_argument("--seeds",type=int,default=2)
    opt=args.parse_args()
    report=dict(openings=openings(),revision=revisions(),cases=[])
    for seed in range(opt.seeds):
        report["cases"].extend(pattern_test(seed))
    loss=max(abs(x["relativeLoss"]) for x in report["cases"])
    print(len(report["cases"]),"geometry recipes passed. Max relative loss",loss)
    opt.output.write_text(json.dumps(report,indent=2)+"\n")


if __name__=="__main__":
    main()
