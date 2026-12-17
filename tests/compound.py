"""Portable ABI, cook, gameplay and replay proof for a multi-piece body."""
import hashlib
import json
import math
import subprocess

from engine_fixture import fixture, sample
from convex import install, portable_replay


def brick(x,y,dx,dy,dz=.3):
    return dict(type="convex",vertices=[
        [x+dx*s,y+dy*t,z] for z in (-dz,dz)
        for s,t in [(-1,-1),(1,-1),(1,1),(-1,1)]],
        triangles=[[0,2,1],[0,3,2],[4,5,6],[4,6,7],[0,1,5],[0,5,4],
                   [3,7,6],[3,6,2],[0,4,7],[0,7,3],[1,2,6],[1,6,5]])


arch=dict(type="compound",parts=[
    brick(-1.5,0,.5,1.5),brick(1.5,0,.5,1.5),brick(0,1.85,2,.35)])
item=dict(shape=arch,mass=5)


def notch():
    floor=[(0,0),(2,0),(2,1),(1,1),(1,2),(0,2)]
    vertices=[[16+x,y,z] for y in (0,1) for x,z in floor]
    indices=[]
    for a,b,c in [(0,1,3),(1,2,3),(0,3,5),(3,4,5)]:
        indices.extend([a,b,c,c+6,b+6,a+6])
    for i in range(6):
        j=(i+1)%6
        indices.extend([i,i+6,j,j,i+6,j+6])
    return dict(mesh=dict(positions=vertices,indices=indices),
                settings=dict(kind="compound",maxShapes=8))


def measure(p,rev):
    desc=json.loads(subprocess.check_output([p.binary,"describe",json.dumps(dict(name="geometry.compound"))],
                                            text=True,env=p.env))
    assert desc["examples"] and "centroids" in desc["summary"]
    doc=json.loads(sample("compound","json"))["items"]
    props,gate=p.mcp("geometry.compound",revision=rev,items=doc+[item])["rows"]
    assert abs(props["volume"]-1/3)<1e-9
    assert math.dist(props["centroid"],[.5,.5,0])<1e-12
    assert [x["mass"] for x in props["parts"]]==[4,4]
    assert gate["frame"]["centerOfMass"]==[0,0,0]
    assert gate["vertices"]==24 and gate["triangles"]==36
    assert gate["contactTolerance"]<1e-5 and abs(gate["volume"]-5.28)<1e-6
    assert [v["firstVertex"] for v in gate["parts"]]==[0,8,16]
    assert [v["firstTriangle"] for v in gate["parts"]]==[0,12,24]
    assert abs(sum(v["mass"] for v in gate["parts"])-5)<1e-8
    extremes=p.mcp("geometry.compound",revision=rev,items=[dict(item,mass=n) for n in (.001,1e6)])["rows"]
    assert math.isclose(extremes[0]["mass"],.001,rel_tol=1e-7) and extremes[1]["mass"]==1e6
    for outside in [.0009,1000001]:
        p.call("geometry.compound",revision=rev,items=[dict(item,mass=outside)],reject="Mass must be")
    p.call("geometry.compound",revision=rev,items=[dict(item,centerOfMass=[1001,0,0])],reject="centerOfMass")
    broken=dict(type="compound",parts=arch["parts"][:2]+[brick(0,1.849,2,.35)])
    p.call("geometry.compound",revision=rev,items=[dict(shape=broken)],reject="overlapping interiors")
    p.call("scene.patch",base=rev,dryRun=True,reject="overlapping interiors",ops=[
        dict(op="create",id="broken",components=dict(Body=dict(shape=broken)))])
    source=notch()
    def cook(**opts):
        return p.mcp("geometry.collision",revision=rev,items=[source],**opts)["rows"][0]
    meta=cook()
    assert meta["shapes"][0]["shape"]["partCount"]==2
    fitted=cook(buffers=True)
    assert fitted["digest"]==meta["digest"]
    cost=fitted["queryCost"]
    assert cost["bodyChecks"]==243 and cost["peakTests"]==2,cost
    assert fitted["shapeCount"]==1 and abs(fitted["volume"]-3)<1e-7,fitted
    piece=fitted["shapes"][0]["shape"]
    assert piece["type"]=="compound" and len(piece["parts"])==2
    assert cook(slice={"shape":0})["shapes"][0]["shape"]==piece
    source["body"]=dict(kind="dynamic",gravityScale=0,terrain=False)
    rev=p.call("geometry.fit",base=rev,id="notch",recipe=source,requestKey="cook")["revision"]
    return rev,gate,dict(digest=fitted["digest"],cost=cost)


def sources(center):
    sphere=dict(kind="static",terrain=False,shape=dict(type="sphere",radius=.2))
    return [
        dict(id="sample",at=[8,3,0],body=dict(kind="dynamic",terrain=False,gravityScale=0,
             centerOfMass=center,**item),components={"ShapeReader":{}}),
        dict(id="ramp",at=[1.5,0,0],body=sphere),
        dict(id="pole",at=[0,0,0],body=sphere)]


def guest_test(p,gate):
    frame=gate["centered"]
    case=dict(ticks=4,entities=sources(frame["centerOfMass"]),
              calls=[dict(method="measure",tick=i) for i in [1,4]])
    report=p.call("plugin.run",id="solids",case=case)["report"]
    first,after=[row["result"] for row in report["methods"]]
    assert first["mass"]==5 and after["mass"]==6
    assert first["axes"]==frame["inertiaOrientation"]
    assert first["moments"]==frame["inertia"]
    assert math.dist(after["moments"],[x*1.2 for x in first["moments"]])<1e-5
    assert abs(first["distance"]-2.5)<1e-6 and first["distance"]==after["distance"]
    return after


def author(p,rev,center):
    basin=dict(form="flat",water="sea",brushes=[dict(center=[50,0],radius=2,core=.9,add=-3)])
    ops=[dict(op="terrain.configure",value=basin),
         dict(op="game.set",field="environment.waterY",value=0),
         dict(op="game.set",field="play.sdk",value=dict(version=1)),
         dict(op="script.set",id="game",source=sample("compound","js"))]
    entities=sources(center)
    decks=dict(type="compound",parts=[brick(0,y-.05,6,.05,1.) for y in (0,3)])
    # Only the left pontoon reaches the basin. Both pivots are on dry land.
    twin=dict(type="compound",parts=[brick(x,0,.5,.5,.5) for x in [-3,3]])
    float_body=dict(kind="dynamic",terrain=False,canSleep=False,buoyancy=4,shape=twin)
    entities.extend([
        dict(id="bank",at=[53,0,0],body=float_body),
        dict(id="dry",at=[65,0,0],body=float_body),
        dict(id="decks",at=[30,0,0],body=dict(kind="static",shape=decks)),
        dict(id="courier",at=[25.75,.9,.25],body=dict(kind="kinematic",terrain=False,
             shape=dict(type="capsule",radius=.3,halfHeight=.6))),
        dict(id="door",at=[-6,0,0],body=dict(kind="static",terrain=False,shape=arch)),
        dict(id="walker",at=[-6,0,2],body=dict(kind="kinematic",terrain=False,
             shape=dict(type="capsule",radius=.18,halfHeight=.6)))])
    for e in entities:
        attrs=dict(Driver={},Body=e["body"])
        if "components" in e:
            attrs["Extensions"]={"solids":e["components"]}
        shape=e["body"]["shape"]
        if shape["type"]=="compound":
            vertices=[]
            indices=[]
            for part in shape["parts"]:
                indices.extend([i+len(vertices) for row in part["triangles"] for i in row])
                vertices.extend(part["vertices"])
            attrs["Visual"]=dict(kind="mesh",positions=vertices,indices=indices,color="#2e7578")
        ops.append(dict(op="create",id=e["id"],at=e["at"],components=attrs))
    ops.append(dict(op="navigation.configure",value=dict(bounds=[24,-1,36,1],cell=.5,
                    profiles=dict(walk=dict(terrain=False)))))
    return p.call("scene.patch",base=rev,ops=ops,requestKey="scene")["revision"]


def decks(p,rev):
    dest=[34.25,0,.25]
    lower=p.call("navigation.route",actor="courier",revision=rev,to=dest)
    assert lower["reachable"],lower
    upper=p.mcp("navigation.route",revision=rev,**{"from":[25.75,3,.25],"to":[34.25,3,.25]})
    assert upper["reachable"],upper
    leap=p.call("navigation.route",actor="courier",revision=rev,to=[34.25,3,.25])
    assert not leap["reachable"],leap
    proof=p.call("navigation.prove",actor="courier",revision=rev,ticks=140,stride=20,
                 goal=dict(to=dest,speed=5))
    assert proof["controllerVerified"] and proof["arrived"],proof
    assert proof["supports"]==["decks"] and proof["unsupportedTicks"]==0
    return dict(lower=lower["reachable"],upper=upper["reachable"],crossing=leap["reachable"],
                verified=proof["controllerVerified"],supports=proof["supports"])


def live_queries(p,rev,run):
    sweep=dict(type="sweep",shape=arch,translation=[0,0,3],displacement=[0,0,-6])
    overlap=dict(type="overlap",shape=dict(type="box",halfExtents=[1.25,.5,.5]),translation=[-6,0,0])
    ray=dict(type="ray",origin=[-6,1.5,2],direction=[0,0,-1],distance=4)
    notch=dict(type="ray",origin=[17.5,2,1.5],direction=[0,-1,0],distance=3)
    solid=dict(notch,origin=[16.5,2,1.5])
    queries=[dict(q,filter=dict(terrain=False)) for q in [sweep,overlap,ray,notch,solid]]
    plan=p.mcp("geometry.query",revision=rev,items=queries)["rows"]
    actual=[p.call("physics.query",run=run,query=q)["hits"] for q in queries]
    assert [row["hits"] for row in plan]==actual
    assert len(actual[0])==1 and actual[0][0]["id"]=="ramp" and abs(actual[0][0]["distance"]-2.5)<1e-5
    assert len(actual[1])==1 and actual[1][0]["id"]=="door" and actual[1][0]["penetration"]>.24
    assert len(actual[2])==1 and abs(actual[2][0]["distance"]-1.7)<1e-5
    assert not actual[3] and len(actual[4])==1 and abs(actual[4][0]["distance"]-1)<1e-5
    return [len(a) for a in actual]


def verify(p,browser):
    rev,guest=install(p,"compound")
    rev,gate,cook=measure(p,rev)
    after=guest_test(p,gate)
    center=gate["centered"]["centerOfMass"]
    rev=author(p,rev,center)
    levels=decks(p,rev)
    run=p.call("run.start",revision=rev,requestKey="start")["run"]
    counts=live_queries(p,rev,run)
    def actor(name,fields):
        return p.call("play.actors",run=run,id=name,fields=fields)["rows"][0]
    def step(a,b,key):
        advanced=p.call("run.step",run=run,expectedTick=a,ticks=b-a,requestKey=key)
        assert advanced["tick"]==b and not advanced.get("error"),advanced
        return advanced["digest"]
    ticks=[1,2,3,4,12,16,20,32,48,90,140]
    marks={}
    path={}
    at=0
    for tick in ticks:
        marks[tick]=step(at,tick,"tick"+str(tick))
        at=tick
        pos=actor("walker",["translation"])["translation"]
        assert math.dist(pos,[-6,0,2-min(tick,32)/8])<1e-5,pos
        path[tick]=pos[2]
        if tick==2:
            snap=p.call("run.snapshot",run=run,expectedTick=tick,requestKey="snap")["snapshot"]
        if tick==4:
            body=actor("sample",["mass","inertia","inertiaOrientation","centerOfMass","autoInertia"])
            assert body["autoInertia"] and body["mass"]==6
            assert body["inertia"]==after["moments"] and body["centerOfMass"]==center
            assert body["inertiaOrientation"]==after["axes"]
            observed=p.call("play.inspect",run=run)["state"]
            assert observed["post"]=="door" and abs(observed["distance"]-1.7)<1e-5
            assert observed["blockers"]==0 and observed["guest"]["mass"]==6
            assert abs(observed["guest"]["distance"]-2.5)<1e-5
    arrived=p.call("play.inspect",run=run)["state"]
    levels["route"]=arrived["route"]
    levels["position"]=actor("courier",["translation"])["translation"]
    assert levels["route"]=="arrived" and arrived["support"]=="decks",arrived
    assert math.dist(levels["position"],[34.25,.9,.25])<.2,levels
    # Restore the authored centre from the root pose and orientation.
    # The force-free motion should carry it on a straight line, even as
    # the offset origin travels in an arc beneath it.
    moving=actor("sample",["translation","rotation","velocity","angularVelocity"])
    q=moving["rotation"]
    x,y,z,w=[c/math.hypot(*q) for c in q]
    up=[2*(x*y-z*w),1-2*(x*x+z*z),2*(y*z+x*w)]
    pivot=[a+b*center[1] for a,b in zip(moving["translation"],up)]
    expected=[8,3+center[1],(ticks[-1]-4)/180]
    spin=(1.5-center[1])*2/after["moments"][0]
    moving["centerWorld"]=pivot
    moving["drift"]=math.dist(pivot,expected)
    assert moving["drift"]<.00025 and abs(x)>.1,moving
    assert math.dist(moving["velocity"],[0,0,1/3])<1e-5,moving
    assert math.dist(moving["angularVelocity"],[spin,0,0])<1e-5,moving
    wet={name:actor(name,["translation"])["translation"][1] for name in ("bank","dry")}
    assert abs(wet["bank"])<.0001 and wet["dry"]<-25,wet
    p.call("run.restore",run=run,snapshot=snap,expectedTick=ticks[-1],requestKey="restore")
    assert step(2,ticks[-1],"restored")==marks[ticks[-1]]
    result=dict(revision=rev,guest=guest,host=hashlib.sha256(p.binary.read_bytes()).hexdigest(),
                counts=counts,cook=cook,center=center,volume=gate["volume"],
                contactTolerance=gate["contactTolerance"],observed=observed,
                walkerZ=path,decks=levels,moving=moving,hullY=wet,marks=marks,restored=True)
    return portable_replay(p,browser,run,result)


if __name__=="__main__":
    with fixture("compound") as (project,browser):
        print(json.dumps(verify(project,browser),indent=2))

