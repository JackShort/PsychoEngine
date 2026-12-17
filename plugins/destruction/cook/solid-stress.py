"""Exercise the installed Wasm cutter through the public invocation ABI.

Check every product, the installed host's body reader and actual resource use.
"""
from pathlib import Path
import json
import math
import runpy
import sys
from mechanics import cross, dot, sub, scale

HERE=Path(__file__).resolve().parent
tools=runpy.run_path(str(HERE/"solid-proof.py"))
gb=tools["gb"]
NAME=tools["NAME"]
read=tools["artifact"]

def specifications():
    # Include a closed, unsupported group to examine the whole solid's
    # convexity in the same pool as its children.
    yield "diagonal",dict(type="planes",planes=[
       dict(normal=[1,.24,.30],point=[-.34,0,0]),
       dict(normal=[1,-.24,.02],point=[.35,0,0])]),"convex",3
    yield "wall",dict(type="masonry",blocks=2,courses=2,stagger=0),"auto",4
    yield "block-frame",dict(type="masonry",blocks=2,courses=2,stagger=0),"compound",4
    yield "parts",dict(type="directional",count=5,grain=[1,.35,.6],seed=42),"compound",5
    yield "grain",dict(type="directional",count=6,grain=[1,1,.17],seed=42),"auto",6
    yield "spokes",dict(type="radial",divisions=8,centre=[0,0,0],normal=[1,2,3],variation=.15,seed=15),"auto",8
    yield "gather",dict(type="clustered",count=7,seed=521,clusters=[[-.45,0,0],[.35,0,.11]]),"auto",7
    yield "cells",dict(type="voronoi",count=12,seed=9),"auto",12
    yield "course",dict(type="masonry",blocks=5,courses=4,stagger=.45,seed=3),"innerBox",22
    yield "limit",dict(type="masonry",blocks=8,courses=4,stagger=0,seed=3),"auto",32
    planes=[dict(point=[0,-.54+1.08*i/32,0],normal=[0,1,0]) for i in range(1,32)]
    yield "strata",dict(type="planes",planes=planes),"convex",32
def check_hull(shape):
    vertices=shape["vertices"]
    count=len(vertices)
    assert 4<=count<=64
    edges=set()
    volume=0
    for ids in shape["triangles"]:
        assert len(set(ids))==3 and 0<=min(ids)<=max(ids)<count
        a,b,c=[vertices[i] for i in ids]
        v=cross(sub(b,a),sub(c,a))
        n=scale(v,1/math.sqrt(dot(v,v)))
        assert max(dot(n,sub(p,a)) for p in vertices)<1e-5
        volume+=dot(a,cross(b,c))/6
        for edge in zip(ids,ids[1:]+ids[:1]):
            assert edge not in edges
            edges.add(edge)
    assert {a for a,b in edges}==set(range(count))
    assert all((b,a) in edges for a,b in edges)
    assert count-len(edges)//2+len(shape["triangles"])==2
    return volume

def check_surfaces(surfaces,report):
    assert surfaces["source"]==report["hash"]
    area=0.
    triangles=0
    for key,row in surfaces["models"].items():
        data=row["request"]["geometry"]
        assert key=="cut-"+row["hash"][:26]
        assert len(data["indices"])==row["triangles"]*3
        for n,t in zip(data["normals"],row["tangents"]):
            assert abs(dot(n,t))<1e-6 and abs(dot(t,t)-1)<1e-6 and abs(dot(n,n)-1)<1e-6
        assert len(data["normals"])==len(data["uv"])==len(data["positions"])==len(row["tangents"])
        points=data["positions"]
        for k,face in enumerate(row["faces"]):
            assert row["inside"]==(face[1]!=0)==(face[0] is None)
            a,b,c=[points[i] for i in data["indices"][3*k:3*k+3]]
            v=cross(sub(b,a),sub(c,a))
            assert dot(v,v)>0
            if not row["inside"]:area+=math.sqrt(dot(v,v))*.5
            triangles+=1
    assert triangles==report["estimatedTriangles"]
    return area
def tensors(p,binding,kind="convex"):
    """Compare full tensors at physics precision, independent of axis ordering.

    The fixtures use a uniform density. Heterogeneous assemblies would need
    to integrate the original tetrahedra separately with their own densities.
    """
    from mechanics import momentum_for
    rows=[]
    for name,item in binding["actors"].items():
        body=item["body"]
        if body["shape"]["type"]!=kind or body["kind"]!="dynamic":continue
        rows.append((name,item))
    comparisons=[]
    for start in range(0,len(rows),8):
        page=rows[start:start+8]
        raw=[dict(shape=item["body"]["shape"],mass=item["body"]["mass"]) for _,item in page]
        host=p.call("geometry."+kind,items=raw)["rows"]
        assert len(host)==len(page)
        for (key,item),solid in zip(page,host):
            body=item["body"]
            tensor=solid["frame"]["tensor"]
            centre=math.dist(body["centerOfMass"],solid["centroid"])
            assert centre<2e-6,(key,centre)
            # Compare the action of both tensors on all coordinate axes.
            sums=[]
            for axis in range(3):
                unit=[int(i==axis) for i in range(3)]
                record=dict(body,rotation=[0,0,0,1],angularVelocity=unit)
                spin=momentum_for(record,True)
                sums.extend(a-b for a,b in zip(spin,tensor[axis]))
            err=math.hypot(*sums)/math.hypot(*(x for row in tensor for x in row))
            assert err<2e-6,(key,err)
            comparisons.append(dict(body=key,centre=centre,relativeFrobenius=err,
                                     shape=kind,planes=solid["faces"],edges=solid["edges"]))
    return comparisons

def analyze(p,lock,spec):
    label,pattern,mode,count=spec
    query={"ops":[dict(op="replace",path="/pattern",value=pattern),
                 dict(op="add",path="/collision",value=mode),
                 dict(op="replace",path="/anchors",value=[]),dict(op="add",path="/free",value=True)]}
    cooked=tools["cook"](p,NAME,lock,"compileSolid",query,label)
    report=cooked["report"]
    budget=cooked["cost"]
    assert budget["fuel"]<budget["fuelLimit"] and report["parts"]==count
    assert report["shape"]["relativeError"]<1e-8
    assert report["actors"]==report["slots"]<=64 and report["active"]==1
    binding=read(p,cooked,"binding")
    detail=read(p,cooked,"geometry")
    surfaces=read(p,cooked,"surfaces")
    probe=read(p,cooked,"probe")
    proof=p.call("plugin.run",id=NAME,case=probe)
    assert proof["report"]["tick"]==1
    area=check_surfaces(surfaces,report)
    expected=2*1.75*1.08+.7*(3.5+2*math.hypot(1.08,.11))
    assert abs(area-expected)<1e-7,(area,expected)
    assert detail["source"]==binding["source"]==report["hash"]
    assert len(detail["pieces"])==count
    assert len(detail["interfaces"])==report["joins"]
    assert len(set(binding["initialOwners"]))==1
    seen={m["id"]:m["body"]["shape"] for m in probe["entities"] if "body" in m}
    errors=[]
    total=0
    compound=0
    for key,geom in detail["hulls"].items():
        shape=binding["actors"][key]["body"]["shape"]
        assert seen[key]==shape
        selected=shape["type"] in ("convex","compound")
        assert selected==geom["installed"]
        mask=geom["mask"]
        if bin(mask).count("1")==1 or mask==(1<<count)-1:
            assert geom["exact"] and (selected or mode=="innerBox"),(key,geom)
        if selected:
            if shape["type"]=="compound":
                compound+=1
                assert geom["components"]==binding["publication"][key]["parts"]
                assert len(shape["parts"])==len(geom["components"])==bin(mask).count("1")
                volume=sum(check_hull(h) for h in shape["parts"])
            else:
                total+=1
                volume=check_hull(shape)
            expected=sum(part["volume"] for i,part in enumerate(detail["pieces"]) if mask&(1<<i))
            errors.append(abs(volume/expected-1))
    assert max(errors,default=0)<1e-6
    if label=="wall":assert report["collision"]["box"]==4
    assert total==report["collision"]["convex"]
    assert compound==report["collision"].get("compound",0)
    if mode=="compound":assert compound>0 and report["collision"]["box"]==0
    assert not report["complete"] or count<=12
    return dict(sha256=lock,method=cooked["method"],key=report["hash"],products=tools["hashes"](cooked),
         tensorComparisons=tensors(p,binding)+tensors(p,binding,"compound"),compound=compound,mode=mode,probe=proof["report"]["digest"],parts=count,joins=report["joins"],complete=report["complete"],slots=report["slots"],
         triangles=report["estimatedTriangles"],exteriorM2=area,cost=budget,convex=total,
         maxVolumeError=max(errors,default=0),boxes=report["collision"]["box"])

if __name__=="__main__":
    root=Path(sys.argv[1]).resolve()
    root.mkdir(exist_ok=False)
    p=gb.Project(root,"patterns")
    base=tools["assemble"].install(p,[NAME])
    lock=tools["release"](p,NAME)
    rows={}
    for spec in specifications():
        if len(sys.argv)>2 and spec[0] not in sys.argv[2:]:continue
        print(spec[0],flush=True)
        row=analyze(p,lock,spec)
        print("  ",row["parts"],"parts",row["convex"],"exact hulls",row["cost"],flush=True)
        rows[spec[0]]=row
        gb.write(root/"checks.json",rows)
    assert rows and base==p.call("session.attach")["revision"]
