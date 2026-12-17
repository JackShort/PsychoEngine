"""Create, observe and export an isolated project with the public SDK."""
from pathlib import Path
import json
import sys
import shutil

ROOT=Path(__file__).resolve().parents[1]
AUTHOR=ROOT/"author"
TOOLS=ROOT.parents[1]/"tools"
sys.path[:0]=[str(AUTHOR),str(TOOLS)]
import guestbuild as gb
import assemble
from recipe import prepare
from bind import binding


def world(project,config,game,*,extras="",names=(),visuals=None,options=None,
          terrain=None,state=None,functions="",bindings=None,budgets=None,active=True,companions=None):
    options=options or {}
    cfg=config["controller"]
    # Keep published visuals on the binding so a cache can validate each track.
    slots={k:v for k,v in config["actors"].items() if active or v["visible"]}
    data=dict(target=cfg["target"],actors=slots,records=config["records"] if active else {})
    if visuals is None:
        visuals={}
        for key,slot in data["actors"].items():
            if "visual" in slot:
                continue
            shape=slot["body"]["shape"]
            if shape["type"]!="box":
                raise ValueError("Publish the prepared mesh for "+key+" and pass its Visual")
            visuals[key]=dict(kind="box",size=[2*x for x in shape["halfExtents"]],
                              color="#d18d5f" if slot["body"]["kind"]=="kinematic" else "#76b9b3")
    for id,visual in visuals.items():
        if id in slots:slots[id]["visual"]=visual
    parameters=options.get("play",{})
    play=dict(dict(sdk=dict(version=1),controls=dict(move=False,look=False),
                   state=state or dict(issues=0)),**parameters)
    floor=terrain or dict(form="void",water="dry")
    setup=dict(data,play=play,floor=floor,eye=options.get("eye",[4,2.5,5]),
               title=options.get("title","Fragments"),
               description=options.get("description","A structural test with reusable public components"),
               environment=options.get("environment",dict(sun=[-.24,.49,-.8],wind=0,clouds=.32,
                                 vegetation=0,rain=0,sunStrength=3.8)),
               focus=options.get("focus",[0,1,0]),fov=options.get("fov",47))
    source=(AUTHOR/"create.psy").read_text()+"""
const d=ctx.input.data
begin(d.title,d.description,d.environment,
 d.play,d.eye,d.focus,d.fov,d.floor)
destructionCreate(d)
"""+extras+"""
let current=await assemble()
for(const release of ctx.input.releases){
 current=await call("plugin.package.install",{...release,base:current.revision,
                     requestKey:ctx.task+"/"+release.id})
}
const mounts=destructionMount(d)
for(const x of d.bindings||[])mounts.push(x)
for(let i=0;i<mounts.length;i+=32){
 current=await call("scene.patch",{base:current.revision,ops:mounts.slice(i,i+32),
              requestKey:ctx.task+"/bind"+i})
}
return {revision:current.revision}
"""
    setup.update(bindings=bindings or [])
    if companions is not None:setup["companions"]=companions
    script="const collection="+json.dumps(cfg,separators=(",",":"))+"\n"
    script+=(AUTHOR/"runtime.psy").read_text()+"\n"+functions+"\n"+game
    selected=["destruction",*names] if active else list(names)
    return assemble.script(project,selected,source,script,setup,budgets=budgets)


def start(project,revision,folder=None):
    if folder is None:
        settings=dict(revision=revision)
    else:
        source=project.export(revision)
        shutil.copytree(source,folder/"web")
        settings=dict(build=project.build)
    return project.call("run.start",**settings,seat=0,requestKey="play")["run"]


def step(project,run,t,target,*,key="step",details=False):
    result=project.call("run.step",run=run,expectedTick=t,ticks=target-t,requestKey=key+str(target))
    if result["tick"]!=target:
        raise AssertionError([result.get("failure","refused"),str(result)[:800]])
    view=project.call("play.inspect",run=run)
    record=dict(tick=target,digest=result["digest"],state=view["state"])
    if details:
        record["actors"]=project.call("play.actors",run=run)
    return record


def stop(project,run,t):
    return project.call("run.stop",run=run,expectedTick=t,requestKey="stop")
def bodies(p,run):
    data=p.call("play.actors",run=run,limit=256,fields=["translation","rotation","visible",
        "velocity","angularVelocity","enabled","sleeping","mass","inertia","centerOfMass","worldCenterOfMass"])
    assert not data["truncated"]
    return {row["id"]:{k:row[k] for k in ("translation","rotation","visible","velocity",
        "angularVelocity","enabled","sleeping","mass","inertia","centerOfMass","worldCenterOfMass")
        if k in row} for row in data["rows"] if "mass" in row}


def route(p,folder,revision,rows,options,commands=None):
    report=dict(build=p.build,revision=revision,commands=commands or [],checkpoints=rows,
                options=options,lock=p.call("plugin.package.list")["lock"])
    gb.write(folder/"route.json",report)
    return report


def verify_owners(config,observed):
    """A member may belong to exactly one enabled, visible collider."""
    seen=0
    owners=[]
    for name,item in config["controller"]["bodies"].items():
        state=observed[name]
        assert state["enabled"]==state["visible"],(name,state)
        if state["enabled"]:
            assert not seen&item["members"],(name,"member claimed twice",seen)
            seen|=item["members"]
            owners.append(name)
    assert seen==(1<<config["controller"]["n"])-1
    return owners
