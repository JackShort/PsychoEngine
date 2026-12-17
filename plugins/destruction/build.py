"""Rebuild the independent Destruction guest with a pinned OuterEngine SDK."""
from pathlib import Path
import sys
ROOT=Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parents[1]/"tools"))
import guestbuild as gb

N=32
B=96
P=64
H=336
T=B+4*N+64+16*N-H
GRANTS={"time.tick","body.read","body.actuate","components.read","components.write",
        "method.read","method.write","scene.query","contacts.read","channel.write",
        "gpu.frame","gpu.storage","gpu.channels","gpu.compute","gpu.render","gpu.scene"}
LIMITS=dict(fuel=2_500_000,memoryPages=5,hostCalls=4096,outputs=2048)


def field(t,n=None,lo=None,hi=None,value=None):
    result=dict(type=t)
    if n:
        result["count"]=n
    if lo is not None:
        result.update(min=lo,max=hi)
    if value is not None:
        result["default"]=value
    return result


def fields(**options):
    return {k:field(v) if isinstance(v,str) else v for k,v in options.items()}


def schema():
    # One bit per physical part. Three words cover up to 96 connections.
    # Geometry, proxy meshes and display names stay in the prepared asset.
    u="u32"
    v="vec3"
    f="f32"
    entity="entity"
    bit="bool"
    pieces=field(u,N)
    flags=field(u,3)
    param=fields(
        revision=u,count=field(u,None,1,N,1),bonds=field(u,None,0,B,0),
        free=bit,part=pieces,local=field(v,N),material=pieces,
        hold=field(entity,N),radius=field(v,N),rest=v,rotation="quat",
        holderFrames=bit,holderPivot=field(v,N),holderRotation=field("quat",N),
        support=entity,original=u,active=field(u,None,1,N,N),rate=field(u,None,1,B,8),
        impulseScale=field(f,None,0,1e4),impactRadius=field(f,None,0,1e4),impactFloor=field(f,None,0,1e7),
        layer=field(u,value=16),mask=field(u,value=4294967295))
    links=fields(
        id=field(u,B),edge=field(u,B),centre=field(v,B),material=field(u,B),
        threshold=field(f,B,0,1.e6),original=field(f,B,0,1.e6),retention=field(f,B,0,1),
        brittle=field(f,B,0,1),retained=field(f,B,0,1.e8),
        input=field(f,B),weight=field(f,B),cause=field(u,B),at=field(u,B),
        failed=flags,goal=flags)
    owners=field(entity,N)
    dispatch=fields(
        members=field(u,P),bodies=field(entity,P),centre=field(v,P),orientation=field("quat",P),poolSize=field(u,None,0,P),
        now=owners,next=owners,supported=u,nextSupported=u,pins=u,goalPins=u,
        effective=u,commit=u,abort=u,plan=flags,planPins=u,pinCause=pieces,planPinCause=pieces,pending=u,restoring=u,
        stateTick=u,topology=u,moved=u,status=u,load=u,
        landed=u,sleep=u,contactCount=u,truncated=u,extraContacts=u,overflowBodies=u,impactCount=u,loadedBonds=u,
        lastRequest=u,lastPayload=field(u,20),lastMethod=u,lastCode=u,lastAffected=u,lastTick=u,
        impulsePart=u,impulsePoint=v,impulse=v)
    # Four independent timed fields keep stable request IDs when slots recycle.
    slots=field(u,4)
    scheduled=fields(active=u,request=slots,end=slots,start=slots,amount=field(f,4),mode=slots,
        affected=field(u,12),weights=field(f,B*4),cause=slots,reason=slots,last=slots,code=slots)
    history=fields(sequence=u,regular=u,lost=u,extraFrom=u,extraTo=u,tick=field(u,H),kind=field(u,H),part=field(u,H),
        bond=field(u,H),point=field(v,H),cause=field(u,H),material=field(u,H),
        input=field(f,H),applied=field(f,H))
    components=dict(Collection=dict(fields=param),Links=dict(fields=links),Dispatch=dict(fields=dispatch),
                    Scheduled=dict(fields=scheduled),History=dict(fields=history),
                    Node=dict(fields=fields(owner=entity,members=u)))
    # Sparse source exceptions keyed by stable part or bond ID.
    components["FragmentPolicy"]=dict(fields=fields(length=field(u,None,0,N+B),
        keys=field(u,N+B),styles=field(u,N+B,0,5),counts=field(u,N+B,0,1024)))
    components["ContactTail"]=dict(fields=fields(
        tick=u,part=field(u,T),material=field(u,T),cause=field(u,T),
        x=field(f,T),y=field(f,T),z=field(f,T),input=field(f,T)))
    components["Debris"]=dict(fields=fields(
        revision=u,materials=field(u,16),styles=field("vec4",16),finish=field("vec4",16,0,1),counts=field(u,16,0,1024),
        launch=field("vec4",value=[0.,2.2,0.,2.4]),
        physics=field("vec4",value=[.054,11.,9.81,.38]),
        cleanup=field("vec4",value=[4.6,.4,3.4,1]),
        floor=field(f,value=0.),capacity=field(u,None,0,65536,800),
        cues=field(u,None,0,32,2),wind=field(f,None,0,4,.1),splash=bit,
        air=field(v,None,-1000.,1000.),airTick=u,drift=field(v,H),
        generation=field(u,H),admitted=field(u,H),reason=field(u,H),lastChange=field(u,H),
        sources=u,allocated=u,dropped=u,expired=u,cleaned=u,evicted=u,through=u,regular=u,lost=u,extraFrom=u,extraTo=u,
        lastRequest=u,lastPayload=field(u,20),lastTick=u,lastAffected=u,lastMethod=u))
    target=fields(target=entity)
    envelope=dict(target,revision=field(u),request=field(u))
    filters=fields(group=u,bond=u,point=v,extent=v,world=bit,shape=field(u,None,0,4),
                   falloff=field(f,None,0,1),material=u)
    ack=fields(accepted=bit,code=u,affected=u,effective=u)
    methods={}
    def query(name,inputs,outputs,budget=55000):
        methods[name]=dict(mode="query",params=dict(target,**inputs),results=outputs,fuel=budget)
    def command(name,params,fuel=480000):
        methods[name]=dict(mode="command",params=dict(envelope,**params),results=ack,fuel=fuel)
    query("event",fields(sequence=u),fields(available=bit,id=u,sequence=u,tick=u,kind=u,
          part=u,bond=u,point=v,cause=u,material=u,input=f,applied=f,cosmetic=bit))
    query("events",fields(after=u),fields(oldest=u,through=u,missed=u,ahead=bit,count=u,
          sequence=pieces,id=pieces,cosmetic=field(bit,N),tick=pieces,kind=pieces,part=pieces,bond=pieces,
          point=field(v,N),cause=pieces,material=pieces,input=field(f,N),applied=field(f,N)),95000)
    # A compact handoff avoids serializing authoring geometry and the entire
    # dispatch and receipt records for every committed gameplay tick.
    # Read a release source only when a slot changes. This also supports
    # world scripts with actorView:"none" or a pose-only projection.
    query("ownerMotion",fields(source=entity),fields(available=bit,enabled=bit,
          translation=v,rotation="quat",velocity=v,angularVelocity=v,worldCenterOfMass=v),12000)
    query("handoff",{},fields(available=bit,revision=u,now=owners,next=owners,
          effective=u,restoring=u,status=u,supported=u,sequence=u,lastRequest=u,lastCue=u))
    query("signal",{},fields(available=bit,revision=u,effective=u,restoring=u,
          status=u,supported=u,sequence=u,lastRequest=u,lastCue=u),12000)
    query("inspect",fields(group=u),fields(available=bit,revision=u,attached=bit,
        supported=u,owner=entity,pending=u,topology=u,sequence=u,active=u,
        landings=u,sleeping=u,contacts=u,dropped=u,extraContacts=u,overflowBodies=u,impacts=u,loadedBonds=u,asOf=u,status=u))
    query("connection",fields(bond=u),fields(available=bit,failed=bit,pending=bit,
          input=f,weight=f,retained=f,threshold=f,cause=u,at=u,material=u,edge=u,point=v))
    query("select",filters,fields(affected=flags,weights=field(f,B),selected=u,code=u),350000)
    command("cancel",fields(field=u),95000)
    query("field",fields(field=u),fields(available=bit,active=bit,field=u,start=u,end=u,
          last=u,code=u,mode=u,amount=f,cause=u,reason=u,affected=flags,weights=field(f,B)),95000)
    command("apply",dict(filters,**fields(mode=field(u,None,0,4),amount=field(f,None,0,1e5),
                  cause=u,delay=field(u,None,0,36000),duration=field(u,None,0,36000))))
    command("detach",fields(group=u,bond=u,cause=u))
    command("anchor",fields(group=u,release=bit))
    command("connect",fields(bond=u))
    command("restore",fields(group=u))
    query("clearance",fields(group=u,shift=v),fields(clear=bit,code=u),340000)
    query("support",fields(part=u),fields(available=bit,supported=bit,part=u,group=u,anchor=u,
          count=u,parts=pieces,bonds=pieces,reachable=u,pins=u,topology=u),320000)
    command("impulse",fields(group=u,point=v,vector=field(v,None,-1e6,1e6)),55000)
    command("cue",fields(point=v,material=u,part=u,cause=u,water=bit),88000)
    command("retire",fields(point=v,extent=v,shape=field(u,None,0,2),material=u,through=u),195000)
    query("emission",fields(material=u,part=u,bond=u),fields(available=bit,source=u,
        specific=bit,count=u,style=u,color=v,finish="vec4"))
    query("bursts",{},fields(available=bit,sequence=u,oldest=u,sources=u,allocated=u,
        dropped=u,expired=u,cleaned=u,evicted=u,through=u))
    query("landings",fields(sequence=u,wind=field(f,None,-1e4,1e4)),fields(
        available=bit,cosmetic=bit,source=u,tick=u,part=u,material=u,cause=u,
        admitted=u,reason=u,lastChange=u,drift=v,splash=bit,count=u,lanes=u,offsetSamples=pieces,
        points=field(v,N)),200000)
    methods["commit"]=dict(mode="command",params=fields(target=entity,revision=u,effective=u),
                            results=ack,fuel=65000)
    methods["abortRestore"]=dict(mode="command",params=fields(target=entity,revision=u,effective=u),
                            results=ack,fuel=350000)
    return dict(channels=dict(impacts=dict(maxBytes=64*128)),systems=["prePhysics","postPhysics"],methods=methods,components=components,
                systemFuel=dict(prePhysics=2_500_000,postPhysics=2_500_000))


def debris_graph():
    def view(resource,name,write=False):
        return dict(resource=resource,name=name,access="readWrite" if write else "read")
    resources=dict(
        sources=dict(kind="buffer",format="vec4f",bytes=64*128,channel="impacts"),
        chips=dict(kind="buffer",format="vec4f",bytes=2048*80),
        statistics=dict(kind="buffer",format="vec4u",bytes=64*32))
    shared=(ROOT/"shaders"/"shapes.wgsl").read_text()+"\n"
    shaders={name:shared+(ROOT/"shaders"/(name+".wgsl")).read_text()
             for name in ("fragmentPose","fragmentShade","fragmentDraw")}
    # Each 128-byte impact packet owns 32 stable, contiguous shader lanes.
    # Four committed bytes therefore reserve one instance in either draw.
    passes=[
      dict(id="fragmentPose",shader="fragmentPose",stage="compute",workgroup=[32,1,1],
           groups=[64,1,1],bindings=[view("sources","emitters"),view("chips","pieces",True),
                                    view("statistics","summary",True)]),
      dict(id="fragmentShade",shader="fragmentShade",stage="draw",vertices=6,instances=2048,
           lighting=dict(version=1,directional=True),
           instanceRows=dict(resource="sources",stride=4,layers=1),
           depth="none",blend="alpha",bindings=[view("sources","emitters"),view("chips","pieces"),
                                                view("@depth","sceneZ")]),
      dict(id="fragmentDraw",shader="fragmentDraw",stage="draw",vertices=36,instances=2048,
           lighting=dict(version=1,directional=True,local=True),
           instanceRows=dict(resource="sources",stride=4,layers=1),
           depth="write",blend="replace",bindings=[view("sources","emitters"),view("chips","pieces"),
                                                  view("@sky","dome"),view("@repeat","tileSampler")])]
    return gb.graph(dict(resources=resources,shaders=shaders,passes=passes))


def sources():
    paths=["build.py","destruction.d.ts"]
    for folder in ["author","examples","tests","shaders"]:
        for path in sorted((ROOT/folder).rglob("*")):
            if path.suffix in (".md",".py",".psy",".mjs",".json",".wgsl",".rs",".jsx",".css"):
                paths.append(path.relative_to(ROOT).as_posix())
    return paths


def build(p):
    decl=ROOT/"destruction.d.ts"
    if not decl.is_file():
        decl.write_text("")
    package=gb.package(p,ROOT, license_id="MIT", name="destruction",title="Destruction",
        description="Material response, structural bonds, body handoff and debris for prepared geometry.",
        version="0.11.2",features=["destruction.prepare","destruction.apply","destruction.connections",
               "destruction.release","destruction.restore","destruction.events","destruction.preview",
               "destruction.fields","destruction.debris","destruction.simulate","destruction.bake","destruction.profile","destruction.observe"],
        simulation=schema(),grants=GRANTS,limits=LIMITS,files=sources(),gpu=debris_graph())
    with gb.sandbox() as session:
        session.call("plugin.package.install",base=session.base,path=str(ROOT),
                     allow={"destruction":sorted(GRANTS)},requestKey="typed")
        host=session.call("plugin.inspect",id="destruction",sdk="typescript")["host"]
        definition=host["simulation"]["files"]["extensions.d.ts"]
        if definition!=decl.read_text():
            decl.write_text(definition)
    return package


if __name__=="__main__":
    with gb.sandbox() as p:
        build(p)
        permit={"destruction":sorted(GRANTS)}
        p.call("plugin.package.install",base=p.base,path=str(ROOT),allow=permit,requestKey="install")
        result=p.call("plugin.package.test",id="destruction",examples=True)
        print("Tests",result["tests"][0]["passed"],"examples",result["examples"]["passed"])
