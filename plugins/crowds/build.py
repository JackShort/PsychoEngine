"""Compile the portable Crowds package with the installed public simulation header."""
from pathlib import Path
import sys
ROOT=Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parents[1]/"tools"))
import guestbuild as gb

VERSION="0.5.3"
PERMISSIONS={"time.tick","body.actuate","body.read","components.read","components.write",
             "navigation.read","controller.read","controller.write","transform.read",
             "method.read","method.write","channel.write","gpu.frame","gpu.storage","gpu.channels","gpu.render","gpu.compute","gpu.scene"}
LIMITS=dict(fuel=4_000_000,memoryPages=12,hostCalls=8192,outputs=2048)
B=393216
N,G,F,P,C,L=256,16,8,32,256,2048


def field(t,lo=None,hi=None,default=None,count=None):
    f=dict(type=t)
    if lo is not None:
        f.update(min=lo,max=hi)
    if default is not None:
        f.update(default=default)
    if count is not None:
        f.update(count=count)
    return f


def uint(hi,d=None,lo=0):return field("u32",lo,hi,d)
def num(lo,hi,d=None):return field("f32",lo,hi,d)
def xyz(d=None):return field("vec3",-100000,100000,d)
def vec(v,lo=0,hi=1000):return field("vec"+str(len(v)),lo,hi,v)
def array(t,n,d=None):return field(t,count=n,default=[d]*n if d is not None else None)
def flag(x=False):return field("bool",default=x)
def fields(**kw):return {k:field(v) if isinstance(v,str) else v for k,v in kw.items()}


def schema():
    methods={}
    group=uint(G,None,1)
    iid=uint(N,None,1)
    point=uint(P,None,1)
    flow=uint(F,None,1)
    gen=uint(4294967295,1,1)
    ack=fields(accepted="bool",code="u32",detail="u32",tick="u32")
    def method(name,results=ack,mode="command",fuel=125000,**kw):
        methods[name]=dict(mode=mode,params=fields(**kw),results=results,fuel=fuel)
    def query(name,results,fuel=115000,**kw):
        method(name,results,mode="query",fuel=fuel,**kw)
    # All mutable ID references are stable numeric handles. Zero is unassigned.
    components={
      "Member":dict(fields=fields(id=iid,group=uint(G),generation=gen,slot=uint(N,0),
          role=uint(65535,0),tags=uint(4294967295,0),priority=num(.05,20,1),
          owner=uint(2,0),partner=uint(N,0),monitor=uint(16,1,1),footprint=vec([.27,.9],.01,100),
          motion="vec4",pose="vec4",status="u32",social="vec4",tick="u32")),
      "Obstacle":dict(fields=fields(margin=num(0,10,0),weight=num(0,5,1)))
    }
    method("motor",group=group,stepHeight=num(0,2,.3),snapDistance=num(0,2,.26),
           slope=num(0,89,50),slides=uint(8,5,1),carry=flag(True))
    query("controller",fields(id="u32",tick="u32",flags="u32",normal="vec3",support="u32",
          blocker="u32",hits="u32",total="u32",requested="vec3",accepted="vec3",owner="u32"),id=iid)
    method("configure",group=group,volume=flag(),profile=uint(4294967295,1,1),
       limits=vec([1.6,5,6,.08],.001,300),bounds=vec([-9999,9999],-100000,100000),
       weights=vec([.38,0,0,.84],0,10),radii=vec([.12,2.6,1.05,1.2],0,20),
       current=xyz([0,0,0]),seed=uint(4294967295,73),stride=uint(16,1,1),
       style=uint(7,0),tint=vec([.18,.36,.72],0,4),scale=num(.02,30,1))
    method("steering",group=group,seek=num(0,8,1),follow=uint(N,0),interest=xyz([0,0,0]),
       # flee, follow, orbit, wander. Each term can be switched off independently.
       influences=vec([0,0,0,0],-10,10),distances=vec([5,1,2,2],.001,200),
       weights=vec([.38,0,0,.84],0,10),radii=vec([.12,2.6,1.05,1.2],0,20))
    method("formation",group=group,shape=uint(9,1),columns=uint(N,1,1),
        spacing=vec([1.2,1.5],.01,100),facing=vec([0,1],-1,1),radius=num(.02,500,3),
        arc=num(.01,6.284,3.14159),leader=uint(N,0),policy=uint(2,0),
        quorum=num(0,1,1),adaptive=flag(True),switchCost=num(0,500,2),fuel=2_500_000)
    method("offsets",group=group,first=iid,count=uint(16,None,1),points=array("vec3",16),
           roles=array("u32",16,0),fuel=1_200_000)
    method("gate",group=group,id=uint(65535,1,1),center=xyz(),width=num(.02,500),
           thickness=num(.01,200,.6),approach=num(.3,200,6),clearance=num(0,2,.045),
           pitch=num(.1,20,.9),open=flag(True),enabled=flag(True))
    method("move",group=group,destination=xyz(),field=uint(F,0),stamp=uint(4294967295,0))
    method("stop",group=group)
    method("pause",group=uint(G),paused=flag(True))
    method("goal",id=iid,generation=gen,destination=xyz(),enabled=flag(True))
    method("join",id=iid,generation=gen,group=uint(G),slot=uint(N,0))
    method("replace",id=iid,generation=gen,group=group,slot=uint(N,0))
    method("interactionPoint",point=point,capacity=uint(8,None,1),owner=field("entity"),
        origin=xyz(),offsets=array("vec3",8),facing=vec([0,1],-1,1),
        wait=xyz([0,0,-1]),step=xyz([0,0,-1]),tolerances=vec([.12,.2],.001,4),
        closed=uint(255,0),tags=uint(4294967295,0),aging=uint(36000,120,1))
    method("reserve",id=iid,generation=gen,point=point,slot=uint(8,0),
           priority=uint(255,0),ttl=uint(360000,1800,1))
    method("release",id=iid,generation=gen,token="u32")
    method("surface",index=uint(31,0),ignore=field("entity"),baked=flag(),fuel=3_850_000)
    query("surfaceInfo",fields(tick="u32",profile="u32",cells="u32",edges="u32",links="u32",
        available="u32",blocked="u32",accepted="u32",revision="u32",radius="f32",height="f32",
        staticRevision=array("u32",8),liveRevision=array("u32",8)))
    query("edge",fields(source="u32",target="u32",open="bool",cost="f32",width="f32",link="u32",
        blocker="u32",flags="u32"),id=uint(L,None,1))
    method("nodes",first=uint(C,None,1),count=uint(32,None,1),points=array("vec3",32),
           floors=array("u32",32,0),fuel=300000)
    method("links",first=uint(L,None,1),count=uint(32,None,1),
           rows=array("vec4",32),flags=array("u32",32,0),fuel=400000)
    method("link",id=uint(L,None,1),open=flag(True))
    method("flowField",field=flow,goal=uint(C,None,1),profile=uint(4294967295,1,1),
        radius=num(.01,20,.3),region=uint(65535,0),policy=uint(65535,0),allow=uint(4294967295,4294967295),
        budget=uint(80,8,1),interval=uint(3600,0),smoothing=num(0,1,.4),
        penalty=num(0,50,0),threshold=num(0,50,.12))
    query("flowCell",fields(status="u32",revision="u32",distance="f32",next="u32",link="u32",
         direction="vec3",floor="u32",settled="bool",density="f32",point="vec3"),field=flow,id=uint(C,None,1))
    query("planner",fields(status="u32",revision="u32",field="u32",age="u32",hits="u32",expansions="u32",
        invalidations="u32",work="u32",goal="u32",waiting="u32",shared="u32"),field=flow)
    query("trace",fields(id="u32",generation="u32",group="u32",slot="u32",status="u32",since="u32",
       position="vec3",velocity="vec3",wish="vec3",requested="vec3",accepted="vec3",
       facing="vec3",phase="f32",target="vec3",correction="vec3",error="f32",remaining="f32",
       neighbours=array("u32",8),truncated="u32",conflicts="u32",blockedBy="u32",progress="f32",
       reversals="u32",stalled="u32",crossed="u32",lane="u32",columns="u32",tier="u32",age="u32",
       field="u32",cell="u32",next="u32",order="u32",point="u32",rank="u32",seat="u32",
       token="u32",expiry="u32",occupied="bool",tick="u32"),id=iid)
    query("inspect",fields(tick="u32",members="u32",arrived="u32",waiting="u32",unreachable="u32",
       states=array("u32",20),crossings="u32",columns="u32",restored="u32",blocking="u32",
       center="vec3",heading="vec3",spread="f32",meanError="f32",cohesion="f32",eta="vec2",done="bool",
       reassigned="u32",vacant="u32",leader="u32",order="u32",field="u32",
       neighbours="u32",checks="u32",truncated="u32",conflicts="u32",updates="u32",oldest="u32",
       overlap="f32",overlapTicks="u32",spacing="f32",events="u32"),group=group,fuel=550000)
    query("queue",fields(owners=array("u32",8),tokens=array("u32",8),occupied="u32",blocked="u32",
       capacity="u32",closed="u32",oldest="u32",waiting="u32",invalidations="u32",
       ids=array("u32",16),ages=array("u32",16)),point=point,offset=uint(N,0),fuel=300000)
    query("events",fields(sequence="u32",tick="u32",id="u32",generation="u32",kind="u32",
       source="u32",value="u32",latest="u32",lost="u32"),after=uint(4294967295,0))
    query("page",fields(ids=array("u32",32),positions=array("vec3",32),motions=array("vec4",32),
       poses=array("vec4",32),detail=array("vec4",32),services=array("vec4",32),tick="u32"),
       first=uint(N,1,1),fuel=280000)
    query("density",fields(count="u32",density="f32",velocity="vec3",speed="f32",waiting="u32",age="u32"),
       center=xyz(),radii=vec([1,1,1],.01,10000),volume=flag(),group=uint(G,0),fuel=280000)
    stream=uint(8,1,1)
    method("stream",filmIds=flag(),stream=stream,count=uint(5000,None,1),columns=uint(256,None,1),
       origin=xyz(),direction=xyz([0,0,1]),spacing=vec([1.4,1.55],.1,80),distance=num(1,10000,30),
       speed=vec([1.2,1.85],.1,12),acceleration=num(.1,30,2.6),radius=num(.06,2,.28),
       stride=uint(16,1,1),seed=uint(4294967295,73),tint=vec([.48,.18,.1],0,4),fuel=1150000)
    method("audience",filmIds=flag(),count=uint(10000,0),columns=uint(1000,100,1),
       origin=xyz(),step=xyz([1,0,1]),tint=vec([.39,.18,.07],0,4),seated=flag(True))
    method("junction",stream=stream,other=uint(8,None,1),quantum=uint(3600,180,1),clearance=num(.04,10,.12),fuel=340000)
    method("admission",stream=stream,open=flag(True))
    query("crossing",fields(integrated="u32",other="u32",owner="u32",token="u32",draining="bool",quantum="u32",
        elapsed="u32",center="vec3",section="vec2",clearance="f32",open="bool",grant="bool",
        inside="u32",admitted="u32",exited="u32",grants="u32",demand="u32",waiting="u32",
        oldest="u32",peak="u32",checks="u32",tick="u32"),stream=stream)
    method("barrier",stream=stream,distance=num(0,10000),closed=flag(True))
    method("redirect",stream=stream,id=uint(5256,None,257),distance=num(-10000,10000))
    query("population",fields(integrated="u32",count="u32",first="u32",columns="u32",tier="u32",stride="u32",
        logical="u32",ambient="u32",revision="u32",replans="u32",checks="u32",updated="u32",
        age="u32",waiting="u32",arrived="u32",longest="u32",minimum="f32",tick="u32"),stream=stream)
    query("pedestrians",fields(integrated="u32",ids=array("u32",32),positions=array("vec3",32),goals=array("vec3",32),
        state=array("vec4",32),heldTicks=array("u32",32),tick="u32"),stream=stream,offset=uint(4999,0))
    for name in ("join","replace","goal","reserve","release","move","gate"):
        methods[name]["fuel"]=370000
    return dict(systems=["prePhysics","postPhysics"],stateBytes=B,methods=methods,components=components,
                channels={"figures":dict(maxBytes=16*(1+4*N)),"district":dict(maxBytes=16*5048),
                          "drawRows":dict(maxBytes=4*3750)},
                systemFuel=dict(prePhysics=4_000_000,postPhysics=3_800_000))


def install(p):
    args=dict(path=str(ROOT),base=p.base,allow={"crowds":sorted(PERMISSIONS)})
    p.call("plugin.package.install",dryRun=True,**args)
    return p.call("plugin.package.install",requestKey="install",**args)["revision"]


def visuals():
    return gb.graph(dict(
      resources={"tiers":dict(kind="buffer",bytes=N*16,format="vec4f"),
                 "district":dict(kind="buffer",bytes=16*5048,format="vec4f",channel="district"),
                 "drawRows":dict(kind="buffer",bytes=4*3750,format="u32",channel="drawRows"),
                 "figures":dict(kind="buffer",bytes=16*(1+4*N),format="vec4f",channel="figures")},
      shaders={f.stem:f.read_text() for f in sorted((ROOT/"shaders").glob("*.wgsl"))},
      passes=[dict(id="detail",stage="compute",workgroup=[64,1,1],groups=[4,1,1],
         bindings=[dict(resource="figures",name="records"),
                   dict(resource="tiers",name="levels",access="readWrite")],shader="tiers"),
         dict(id="distant",stage="draw",depth="write",vertices=6,instances=15000,
         instanceRows=dict(resource="drawRows",stride=4,layers=4),
         bindings=[dict(resource="district",name="travel"),
                   dict(resource="drawRows",name="laneRows")],shader="district",lighting=dict(version=1,directional=True,local=True)),
         dict(id="contact",stage="draw",depth="test",vertices=12,instances=N,blend="alpha",instanceRows=dict(resource="figures",stride=64),
         bindings=[dict(resource="figures",name="records")],shader="shadows"),
         dict(id="actors",stage="draw",depth="write",vertices=32*96,instances=N,instanceRows=dict(resource="figures",stride=64),
         bindings=[dict(resource="figures",name="records"),dict(resource="tiers",name="levels")],shader="figures",lighting=dict(version=1,directional=True,local=True))]))


def build(p):
    d=ROOT/"crowds.d.ts"
    d.touch(exist_ok=True)
    files={"build.py","crowds.d.ts","shaders/figures.wgsl","shaders/shadows.wgsl","shaders/district.wgsl","shaders/tiers.wgsl"}
    for name in ("examples","profiles","tests"):
        for f in (ROOT/name).rglob("*"):
            if f.is_file() and f.suffix in {".py",".psy",".json",".md",".mjs",".jsx",".css"}:
                files.add(f.relative_to(ROOT).as_posix())
    gb.package(p,ROOT, license_id="MIT", name="crowds",title="Crowds",version=VERSION,
        description="Direct groups, fields, queues and flocks with inspectable collision-aware steering.",
        features=["crowd.groups","crowd.steering","crowd.flow","crowd.queues","crowd.diagnostics"],
        simulation=schema(),grants=PERMISSIONS,limits=LIMITS,files=sorted(files),gpu=visuals())
    with gb.sandbox() as isolated:
        install(isolated)
        decl=isolated.call("plugin.inspect",id="crowds",sdk="typescript")["host"]["simulation"]["files"]["extensions.d.ts"]
    if d.read_text()!=decl:d.write_text(decl)
    install(p)
    return p.call("plugin.package.test",id="crowds",examples=True)


if __name__=="__main__":
    with gb.sandbox() as p:
        result=build(p)
        print(result["tests"][0]["passed"],"fixtures and",result["examples"]["passed"],"examples passed")
        print(p.call("plugin.package.list")["lock"]["crowds"])
