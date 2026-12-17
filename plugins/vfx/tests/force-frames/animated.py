"""Verify mixed frame forces against an independent reference in a posed game."""
from pathlib import Path
import argparse
import json
import math
import sys

here=Path(__file__).resolve().parent
sys.path.insert(0,str(here.parent))
from project import Project,write,key,build
from visual_diagnostics import make_character

def tag(label):
    value=2166136261
    for b in label.encode():
        value=((value^b)*16777619)&0xffffffff
    return value

def attach(c,rev):
    first=c("models.prepare",base=rev,requestKey=key(),**make_character())
    profile=dict(sockets=dict(grip=dict(role="hand.L",offset=[0,-.119,.026],accepts=["prop"])))
    model=c("models.assemble",base=first["revision"],source="unit",id="guide",parts={},profile=profile,requestKey=key())
    mesh=c("models.mesh",id="guide",table="nodes",limit=256)
    bind=c("plugin.animation.bind",base=model["revision"],asset="guide",meshId=mesh["meshId"],requestKey=key())
    # Binding changes the project revision. Acquire its own pinned tables.
    bound=c("models.mesh",id="guide",table="nodes",limit=256,revision=bind["revision"])
    assert mesh["meshId"]==bound["meshId"]
    mesh=bound
    nodes={r["name"]:r["poseKey"] for r in mesh["rows"]}
    def table(name,**extra):
        return c("models.mesh",id="guide",table=name,pin=mesh["pin"],limit=256,**extra)["rows"]
    joints={(row["skin"],row["joint"]):row for row in table("joints")}
    for piece in table("pieces"):
        if piece["skin"] is None:continue
        available=[]
        for v in table("vertices",piece=piece["index"]):
            i=nodes["wrist.L"]
            if i in v["nodes"] and sum(w>0 for w in v["weights"])>=2:
                w=v["weights"][v["nodes"].index(i)]
                if 32<w<225:available.append((abs(w-128),v))
        if available:break
    row=min(available,key=lambda e:e[0])[1]
    palette=[joints[piece["skin"],j] for j in row["joints"]]
    assert [item["poseKey"] for item in palette]==row["nodes"]
    shared=dict(owner="pilot",part=tag("Visual"),asset=mesh["assetKey"],meshId=bind["details"]["meshWords"])
    grip=dict(shared,node=nodes["socket.grip"],offset=[.05,.025,0])
    skin=dict(shared,nodes=row["nodes"],position=row["morphedPosition"],
              weights=[w/255 for w in row["weights"]],inverseBind=sum((j["inverseBind"] for j in palette),[]))
    program=(here/"animated.game.psy").read_text()
    program=program.replace("__GRIP__",json.dumps(grip)).replace("__SKIN__",json.dumps(skin))
    return bind["revision"],program,dict(mesh=mesh["meshId"],socket=grip["node"],piece=piece["index"],vertex=row["index"],weights=skin["weights"])

def particle(name,at,space,updates):
    return dict(id=name,capacity=2,space=space,shape=dict(type="point",at=at),
                spawn=dict(bursts=[dict(time=.1,count=1)]),
                render=[dict(type="sprite",emissive=True)],
                init=dict(life=3,width=.06,tint="#78efff" if space=="local" else "#ff8029"),update=updates)

def effect():
    return dict(id="charm",schema=1,emitters=[
        particle("marker",[.2,0,0],"local",[]),
        particle("moving",[0,.14,.07],"world",[
           dict(id="swirl",type="orbit",axis=[1,0,0],origin=[.05,0,0],strength=2.4,frame="instance"),
           dict(id="eddy",type="vortex",axis=[1,0,0],strength=.4,frame="instance"),
           dict(id="pull",type="attract",strength=.55,frame="instance"),
           dict(id="out",type="repel",strength=.12,frame="instance"),
           dict(id="lift",type="gravity",value=[.5,0,0],frame="instance"),
           dict(id="down",type="gravity",value=[0,-.65,0],frame="world")])
    ])

def delta(a,b):return [x-y for x,y in zip(a,b)]
def add(a,b):return [x+y for x,y in zip(a,b)]
def mul(a,v):return [x*v for x in a]
def unit(a):return mul(a,1/math.hypot(*a))
def cross(a,b):return [a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
def rotate(a,u,angle):
    dot=sum(x*y for x,y in zip(a,u))
    return add(mul(a,math.cos(angle)),add(mul(cross(u,a),math.sin(angle)),mul(u,dot*(1-math.cos(angle)))))

def verify(captures):
    assert len(captures)==14
    metrics={}
    for index,name in enumerate(["socket","skin"]):
        motion=[]
        errors=[]
        for i in range(0,len(captures),2):
            assert captures[i+1]["tick"]==captures[i]["tick"]+1
            first,last=[q["pair"][index] for q in captures[i:i+2]]
            assert math.dist(last["prior"],first["point"])<1e-6
            center=last["frame"]
            x=delta(last["marker"],center)
            axis=unit(x)
            pivot=add(center,mul(x,.25))
            spun=add(pivot,rotate(delta(first["point"],pivot),axis,2.4/60))
            v=rotate(first["velocity"],axis,2.4/60)
            radius=delta(spun,center)
            v=add(v,mul(unit(cross(axis,radius)),.4/60))
            v=add(v,mul(unit(radius),(.12-.55)/60))
            v=add(v,add(mul(axis,.5/60),[0,-.65/60,0]))
            nextPoint=add(spun,mul(v,1/60))
            motion.append((center,axis))
            errors.append([math.dist(nextPoint,last["point"]),math.dist(v,last["velocity"])])
        pts,dirs=zip(*motion)
        moved=max(math.dist(pts[0],v) for v in pts)
        turned=max(math.dist(dirs[0],v) for v in dirs)
        worst=[max(vals) for vals in zip(*errors)]
        measurements=dict(pairs=len(errors),travelM=moved,directionChange=turned,
            maxPositionErrorM=worst[0],maxVelocityErrorMps=worst[1])
        print(name,measurements,flush=True)
        assert moved>.1 and turned>.5 and max(worst)<.00005
        metrics[name]=measurements
    return metrics

def run(p):
    c=p.client
    p.rev,program,binding=attach(c,p.rev)
    plan=p.cook("inspect",dict(effect=effect()))
    p.bind(plan)
    mark,moving=plan["report"]["emitters"]
    assert [e["frame"] for e in moving["forceFrames"]]==["instance"]*5+["world"]
    sdk=dict(version=1,actorView="none")
    req=dict(vfx=dict(abi=2,input=True,methods=dict(play="command",socket="command",skin="command",inspect="query",particle="query")))
    state=dict(marker=mark["key"],moving=moving["key"],captures=[])
    ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
        dict(op="game.set",field="play.state",value=state),
        dict(op="game.set",field="play.sdk",value=sdk),
        dict(op="game.set",field="play.extensionRequirements",value=req),
        dict(op="script.set",id="game",source=program),
        dict(op="create",id="pilot",at=[-.31,0,0],components={
            "Driver":{},"Visual":dict(kind="model",asset="guide",clip="wave",size=[1,1.05,1],translation=[.025,.04,0])})]
    p.rev=c("scene.patch",base=p.rev,ops=ops,requestKey=key())["revision"]
    assert c("plugin.animation.inspect",asset="guide",revision=p.rev)["active"]
    sealed=build(c,p.path,p.rev,c("plugin.inspect"))
    path="dist/"+sealed["build"]
    c("export.web",build=sealed["build"],path=path,requestKey=key())
    run=c("run.start",build=sealed["build"],seat=0,requestKey=key())["run"]
    packet=dict(**sealed,release=p.release,export=str(p.path/path),bind=binding,commits=[])
    tick=0
    try:
        for target in [7,14,46,81]:
            step=c("run.step",run=run,expectedTick=tick,ticks=target-tick,requestKey=key())
            tick=step["tick"]
            assert tick==target,step.get("error")
            packet["commits"].append([tick,step["digest"]])
            if target==14:snap=c("run.snapshot",run=run,expectedTick=tick,requestKey=key())["snapshot"]
        packet["seed"]=c("run.recording",run=run)["recording"]["seed"]
        states=c("play.inspect",run=run)["state"]["captures"]
        write(p.out/"captures.json",states)
        packet["errors"]=verify(states)
        step=c("run.restore",run=run,snapshot=snap,expectedTick=tick,requestKey=key())
        tick=14
        again=c("run.step",run=run,expectedTick=tick,ticks=67,requestKey=key())
        tick=again["tick"]
        assert [tick,again["digest"]]==packet["commits"][-1]
        assert c("play.inspect",run=run)["state"]["captures"]==states
    finally:c("run.stop",run=run,expectedTick=tick,requestKey=key())
    write(p.out/"native.json",packet)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    args=parser.parse_args()
    if args.out.exists():parser.error("Use a fresh output directory")
    run(Project(args.package,args.out))
