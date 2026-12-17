"""A single content-addressed asset, six views, verified model and body coordinate systems.

From the package directory with ENGINE and ENGINE_HOME set to one public kit,
run python3 -B tests/visuals.py /new/folder, then
node author/preview.mjs /new/folder.
"""
from io import BytesIO
import argparse
import json
import math
from pathlib import Path
import random
import struct
import sys
import zlib
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

ROOT=Path(__file__).resolve().parents[1]
sys.path[:0]=[str(ROOT/"author"),str(ROOT.parents[1]/"tools")]
import guestbuild as gb
from recipe import prepare
from solid import Problem, digest, flat, mean, plus, scale, sub, dot
from bind import rotate, proxy
from publish import publish, body_geometry


def voussoir(i,count=13):
    """One closed, bevelled arch stone. Local face UVs fit the incised bands."""
    step=math.pi/count
    key=i==count//2
    small,big=(1.51,2.84) if key else (1.65,2.66)
    centre=2.52
    def point(a,r):
        return (r*math.cos(a),centre+r*math.sin(a),0.)
    a,b=i*step+.002,(i+1)*step-.002
    polygon=[point(a,small),point(a,big),point(b,big),point(b,small)]
    origin=mean(polygon)
    depth=.65 if key else (.495+.013*math.cos(3*i))
    faces=[]
    mat="azure" if key else "carved"
    prev=None
    for z,k in [(-depth,.92),(-depth+.035,1.),(depth-.035,1.),(depth,.92)]:
        row=[plus(plus(origin,scale(sub(p,origin),k)),(0,0,z)) for p in polygon]
        if prev is None:
            faces.append(flat(row[::-1],"stone","back"))
        else:
            for t in range(4):
                j=(t+1)%4
                faces.append(flat([prev[t],prev[j],row[j],row[t]],"stone","cheek"))
        prev=row
    # Split directly into two triangles, avoiding fan retriangulation across
    # a carved inset whose outer and inner arc have different lengths.
    front=flat(row,mat,"relief")
    uv=[(1.,1.),(1.,0.),(0.,0.),(0.,1.)]
    corners=[c._replace(uv=q) for c,q in zip(front.corners,uv)]
    triangles=[(f.material,t) for f in faces for t in f.triangles()]
    triangles.extend([(mat,[corners[j] for j in ids]) for ids in [(0,1,2),(0,2,3)]])
    vs=[c for slot,tri in triangles for c in tri]
    return dict(kind="mesh",positions=[c.p for c in vs],normals=[c.normal for c in vs],
        uv=[c.uv for c in vs],tangents=[c.tangent for c in vs],
        triangles=[[i*3+j for j in range(3)] for i in range(len(triangles))],
        materials=[slot for slot,tri in triangles])


def arch():
    regions=[]
    for side,x in [("west",-2.155),("east",2.155)]:
        def block(kind,y,dx,dy,dz,material,pattern=None):
            regions.append(dict(id=side+"-"+kind,source=dict(kind="box",centre=[x,y,0],
                     material=material,size=[dx,dy,dz]),fracture=pattern or dict(pattern="existing")))
        block("foundation",.18,1.53,.36,1.58,"basalt")
        block("foot",.46,1.28,.20,1.28,"trim")
        block("pier",1.39,1.04,1.66,1.03,"stone",dict(pattern="masonry",width=2.,
              stagger=0,courseHeight=.42,joint=.018,seed=42))
        block("capital",2.31,1.18,.18,1.25,"basalt")
        block("spring",2.46,1.34,.12,1.4,"trim")
    for i in range(13):
        cut=dict(pattern="existing")
        if i==6:
            cut=dict(pattern="custom",planes=[
                dict(normal=[.8,.14,.62],point=[.03,4.75,0]),
                dict(normal=[-.15,.92,-.44],point=[0,4.83,0])],seed=42)
        regions.append(dict(id=f"course-{i:02d}",source=voussoir(i),fracture=cut))
    cfg=dict(id="solstice",regions=regions,mode="structural",material="stone",
             interior=dict(material="agate",texelsPerMetre=384,textureSize=256))
    initial,_=prepare(cfg)
    parts=initial["parts"]
    def children(name):
        return sorted(initial["regions"][name]["pieces"])
    def closest(region,c):
        return min(children(region),key=lambda k:math.dist(parts[k]["physics"]["centre"],c))
    joins=[]
    def connect(a,b,at,normal,area):
        joins.append(dict(id="seam"+str(len(joins)),first=closest(a,at),second=closest(b,at),
                          centre=at,normal=normal,area=area))
    for side,x,i in [("west",-2.155,12),("east",2.155,0)]:
        for a,b,y,w in [("foundation","foot",.36,1.35),("foot","pier",.56,1.0),
                        ("pier","capital",2.22,1.),("capital","spring",2.4,1.16)]:
            connect(side+"-"+a,side+"-"+b,[x,y,0],[0,1,0],w)
        connect(side+"-spring",f"course-{i:02d}",[x,2.52,0],[0,1,0],.96)
    for i in range(12):
        a=math.pi*(i+1)/13
        at=[2.155*math.cos(a),2.52+2.155*math.sin(a),0]
        connect(f"course-{i:02d}",f"course-{i+1:02d}",at,[-math.sin(a),math.cos(a),0],.94)
    cfg.update(joins=joins,
        clusters=[dict(id=s+"-column",members=[k for k in parts if k.startswith(s+"-")])
                  for s in ("west","east")]+[
            dict(id=key,members=[k for i in indices for k in children(f"course-{i:02d}")])
            for key,indices in [("rising",range(6)),("key",[6]),("setting",range(7,13))]],
        groups=[dict(id="feet",members=["west-foundation","east-foundation"])],
        anchors=[dict(group="feet",target="world")])
    return prepare(cfg)

from quarry import png, relief, maps_for

def roundtrip(asset,row,streams):
    rotation=row.get("rotation",[0,0,0,1])
    largest=0
    count=0
    for stream in streams:
        for index,(label,i) in enumerate(stream["corners"]):
            part=asset["parts"][label]
            source=part["mesh"]["vertices"][i]
            expected=plus(part["physics"]["pivot"],source["position"])
            computed=plus(row["pivot"],rotate(rotation,stream["positions"][index]))
            assert stream["uv"][index]==source["uv"]
            largest=max(largest,math.dist(expected,computed))
            for key in ("normal","tangent"):
                largest=max(largest,math.dist(source[key],rotate(rotation,stream[key+"s"][index])))
            count+=1
    assert largest<1.e-10
    return dict(count=count,maxError=largest)


def read_stream(project,model,revision,stream):
    """Read each cooked corner through the public pin, including both LODs."""
    expected=stream["positions"]
    maximum=[0.,0.,0.]
    checked=0
    model_id=None
    pin=None
    for lod in ("fine","coarse"):
        args=dict(id=model,revision=revision,table="vertices",lod=lod,piece=0,limit=4096)
        n=0
        covered=set()
        while True:
            if pin:
                args["pin"]=pin
            table=project.call("models.mesh",**args)
            assert table["start"]==n
            if pin:
                assert table["pin"]==pin and table["meshId"]==model_id
            pin=table["pin"]
            model_id=table["meshId"]
            for v in table["rows"]:
                n+=1
                # The cooker may reorder and merge identical corners. Locate
                # the closest matching seam using all three source attributes.
                def mismatch(i):
                    return (math.dist(v["restPosition"],expected[i]),
                            math.dist(v["normal"],stream["normals"][i]),
                            math.dist(v["uv"],stream["uv"][i]))
                deltas=[mismatch(i) for i in range(len(expected))]
                covered.update(i for i,(x,norm,uv) in enumerate(deltas) if x<2e-5 and norm<.016 and uv<2e-5)
                residual=min(deltas,key=lambda e:e[0]+e[2]+e[1]*.01)
                maximum=[max(a,b) for a,b in zip(maximum,residual)]
                assert residual[0]<2e-5 and residual[1]<.016 and residual[2]<.00002,(lod,model,v,residual)
            if not table["truncated"]:
                assert n==table["total"] and n>0
                break
            args["cursor"]=table["cursor"]
        assert len(covered)==len(expected),(model,lod,len(covered),len(expected))
        checked+=n
    return dict(checked=checked,pin=pin,meshId=model_id,position=maximum[0],normal=maximum[1],uv=maximum[2])

def verify(p,asset,pub,bodies,materials,folder):
    source=pub["revision"]
    active=p.call("session.attach")["revision"]
    assert active==source
    rows={}
    checked={}
    for name,b in bodies.items():
        streams=body_geometry(asset,b,materials)
        rows[name]=roundtrip(asset,b,streams)
        assert name in pub["visuals"]
        for derived,expected in zip(pub["bodies"][name]["slots"],streams):
            model=derived["asset"]
            assert derived["uvHash"]==digest(expected["uv"])
            assert pub["models"][model]["variants"]["fine"]["triangles"]==len(expected["indices"])//3
            assert len(pub["models"][model]["inputs"])==2
            assert derived["inside"]==(derived["slot"]=="agate")
            if model not in checked:
                checked[model]=read_stream(p,model,source,expected)
    # A multi-piece object uses a different pivot and a principal frame that
    # need not be aligned to any member. The source asset stays immutable.
    arch=["course-03","course-04","course-05"]
    composite=proxy(asset,arch,True)
    composite_check=roundtrip(asset,composite,body_geometry(asset,composite,materials))
    assert math.hypot(*composite["rotation"][:3])>.01
    tilted=dict(composite,rotation=[.2,.3,.4,math.sqrt(.71)])
    tilted_check=roundtrip(asset,tilted,body_geometry(asset,tilted,materials))
    candidate=publish(p,asset,{"tier":composite},materials=materials,dry_run=True)
    assert candidate["revision"]==source and candidate["dryRun"]
    assert candidate["visuals"]["tier"]["kind"]=="group"
    assert len(candidate["visuals"]["tier"]["parts"])>=2
    assert p.call("session.attach")["revision"]==source
    repeated=publish(p,asset,{"course-05":bodies["course-05"]},materials=materials)
    assert repeated["revision"]==source and all(x["reused"] for x in repeated["models"].values())
    def refusal(expected,fn):
        try:
            fn()
            raise AssertionError("Expected "+expected)
        except Problem as e:
            assert e.diagnostic["code"]==expected,e.diagnostic
            return e.diagnostic
    restricted,_=prepare(dict(id="restricted",source=dict(kind="box",size=[.8,.9,1.],
        provenance=dict(asset="sample",rights=dict(license="Local use",author="Test",distribute=False)))))
    restricted_body={"only":dict(parts=["restricted"],pivot=[0,0,0])}
    protected=publish(p,restricted,restricted_body,dry_run=True)
    assert protected["visuals"]["only"]["kind"]=="model"
    assert all(not r["distribute"] and r["license"]=="Local use" for r in protected["models"].values())
    errors=[
        refusal("publish.stale",lambda:publish(p,asset,bodies,base=pub["base"])),
        refusal("publish.rotation",lambda:publish(p,asset,{"tier":dict(composite,rotation=[0,0,0,2])})),
        refusal("publish.missing",lambda:publish(p,asset,{"tier":dict(composite,parts=["unknown"])})),
        refusal("asset.digest",lambda:publish(p,dict(asset,id="replacement"),bodies))]
    assert p.call("session.attach")["revision"]==source
    interior=sum(s["triangles"] for x in pub["bodies"].values() for s in x["slots"] if s["inside"])
    exterior=sum(s["triangles"] for x in pub["bodies"].values() for s in x["slots"] if not s["inside"])
    assert interior and exterior
    total=sum(x["checked"] for x in checked.values())
    gb.write(folder/"verification.json",dict(source=asset["hash"],members=rows,readbacks=checked,
        combined=composite_check,oblique=tilted_check,blockedDistribution=True,refusals=errors,reused=repeated["revision"],interior=interior,
        exterior=exterior,vertices=total,models=len(checked),
        worst={k:max(x[k] for x in checked.values()) for k in ("position","normal","uv")}))
    print("Checked",total,"cooked vertices",interior,"cut and",exterior,"original triangles",flush=True)


def main():
    from preview import preview
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    out=ap.parse_args().out.resolve()
    out.mkdir(parents=True)
    asset,report=arch()
    gb.write(out/"preparation.json",report)
    gb.write(out/"recipe.json",asset["recipe"])
    assert prepare(json.loads((out/"recipe.json").read_text()))[0]["hash"]==asset["hash"]
    bodies={k:proxy(asset,[k],True) for k in asset["parts"]}
    with gb.sandbox() as p:
        receipt=preview(p,asset,out,bodies=bodies,materials=maps_for(p),verify=verify)
        print("Verified",receipt["build"],receipt["partCount"],"fragments",receipt["bonds"],"bonds")


if __name__=="__main__":
    main()
