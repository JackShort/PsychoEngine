"""Public scene assembly, local install, replay and clean removal."""
import argparse
import math
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
SDK = Path(os.environ["ENGINE_HOME"])
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(SDK / "scripts"))
from author import with_libraries
from build import guestbuild, PERMISSIONS
from authoring.workshop import LIB, Workshop, save, visuals


DRIVERS=[("leaf","valley-oak",1),("fir","spruce",2),("poppy","poppy",3),("reed","reed",4),
         ("fern","fern",3),("grass","fescue",3)]
RUNTIME=(ROOT/"runtime/fields.psy").read_text()
SCHEDULE=[
 (18,"season"),(38,"season"),(58,"season"),(78,"gap"),(98,"grow"),(148,"camera"),
 (177,"camera"),(197,"camera"),(218,"camera"),(227,"foot"),(298,"wheel"),
 (375,"camera"),(378,"grow"),(390,"wind"),(423,"coating"),(438,"coating"),
 (451,"coating"),(468,"harvest"),(483,"grow"),(494,"wind")]
VIEWS=[
 (12,"autumn"),(32,"winter"),(52,"spring"),(72,"summer"),
 (92,"gap"),(140,"recovery"),(168,"brook"),(188,"ridge"),(208,"canopy"),
 (240,"walker"),(295,"foot-rest"),(311,"vehicle"),(368,"wheel-rest"),
 (385,"calm"),(393,"front"),(414,"gust"),(429,"wet"),(444,"snow"),(460,"dry"),
 (470,"felled"),(521,"retired")]


def flag(ws):
    verts=[]
    indices=[]
    for i in range(10):
        for j in (0,1):
            verts.append([i*.146,.64*j-i*.008,0])
            if i and j:
                n=i*2
                indices.extend([n-2,n,n-1,n,n+1,n-1])
    clips=[]
    for name,scale in (("breeze",.23),("gust-x",.69),("gust-z",-.44)):
        clips.append(dict(name=name,channels=[dict(node="free",path="rotation",times=[0,.5,1],
          values=[[0,math.sin(a),0,math.cos(a)] for a in [-scale,0,scale]])]))
    r=ws.client.call("models.prepare",base=ws.base,id="field-flag",requestKey="flag",
        geometry=dict(kind="mesh",positions=verts,indices=indices),license="Original wind indicator",
        author="OuterEngine Vegetation",distribute=True,settings=dict(
        rig=dict(type="custom",testPose=False,joints=[
          dict(name="fixed",position=[0,.3,0],tip=[.22,.3,0]),
          dict(name="free",parent="fixed",position=[.22,.3,0],tip=[1.3,.3,0])]),
        animations=clips))
    ws.base=r["revision"]


def assemble(p):
    ws=Workshop(p,p.temp)
    ws.materials()
    flag(ws)
    defs=ws.run("""
return ctx.input.drivers.map(([name,id,guild],i)=>plantFields.traits(
   vegetation.species(ctx.input.book,id),i+1,101+i,guild))
""",dict(book=ws.book,drivers=DRIVERS),lib=LIB+"\n"+RUNTIME)
    generated={}
    for role,name,guild in DRIVERS+[("stump","stump",0),("log","log",0)]:
        plant=ws.generate(name,age=.87,detail=.8 if role=="leaf" else .51)
        generated[role]=visuals(plant)
    program=ROOT/"examples/grove.psy"
    args={"modules":{},"generated":generated,"gameplay":RUNTIME+"\nconst plantProfiles="+
            json.dumps(defs,separators=(",",":"))+"\n"+program.with_suffix(".game.psy").read_text()}
    result=ws.run(with_libraries(program),args,"grove",lib="")
    print("Core plots",len(result["planted"]),"decorative",result["decorative"],flush=True)
    assert len(result["planted"])==128 and result["decorative"]>600
    save(p.temp/"models.json",dict(generated=generated,profiles=defs,surfaces=ws.surfaces))
    return result

def observe(p,rev,tag):
    run=p.call("run.start",revision=rev,seat=0,requestKey="run/"+tag)["run"]
    for tick,k in SCHEDULE:
        for offset,inputs in [(0,{k:1}),(2,{})]:
            name="i"+str(tick+offset)
            p.call("run.input",run=run,expectedTick=0,command=dict(action="input",id=name,
               tick=tick+offset,input=inputs),requestKey=tag+"/"+name)
    rows=[]
    previous=0
    for tick,id in VIEWS:
        step=p.call("run.step",run=run,expectedTick=previous,ticks=tick-previous,
               requestKey=tag+"/step"+str(tick))
        if step.get("tick")!=tick:
            raise RuntimeError(str(step.get("failure",step))[:1200])
        observation=p.call("play.inspect",run=run)
        state=observation["state"]
        rows.append(dict(tick=tick,id=id,state=state,digest=step["digest"],
                         guest=observation.get("extensions",{}).get("vegetation",{})))
        print(tag,id,tick,state["living"],state.get("maxBend",0),flush=True)
        previous=tick
    save(p.temp/(tag+"-native.json"),rows)
    return rows


def enable(p, scene):
    plugin = p.call("plugin.package.install", path=str(ROOT),
                    allow={"vegetation": sorted(PERMISSIONS)},
                    base=scene["revision"], requestKey="install")
    ops = [{"op": "game.set", "field": "play.state", "value": dict(scene["state"], online=True)}]
    return p.call("scene.patch", base=plugin["revision"], ops=ops + scene["planted"],
                  requestKey="active")["revision"]


def disable(p, base, scene):
    ops = [{"op": "game.set", "field": "play.state", "value": scene["state"]}]
    ops.extend({"op": "remove", "entity": e["id"]} for e in scene["planted"])
    edit = p.call("scene.patch", base=base, ops=ops, requestKey="unbind")
    return p.call("plugin.package.remove", id="vegetation", base=edit["revision"],
                  requestKey="remove")["revision"]


def export(p, base, tag):
    samples=observe(p,base,tag)
    dest = p.export(base, tag)
    verification = json.loads(subprocess.check_output([p.binary, "verify", dest], env=p.env))
    assert verification["build"] == p.build
    route = p.call("route.play", build=p.build, route="view", runner="native",
                   requestKey="native/" + tag)
    if route["verdict"] != "pass":
        raise AssertionError(str(route)[:1100])
    print(tag, p.build, dest, flush=True)
    return {"tag": tag, "build": p.build, "export": str(dest), "verified": verification, "schedule": SCHEDULE, "samples": samples}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--active", action="store_true")
    args = parser.parse_args()
    root = args.out.resolve()
    root.mkdir(parents=True)
    p = guestbuild.Project(root, "grove")
    scene = assemble(p)
    records = {}
    if not args.active:
        records["control"] = export(p, scene["revision"], "control")
    active = enable(p, scene)
    records["active"] = export(p, active, "active")
    guestbuild.write(root / "grove.json", records)
    if not args.active:
        removed = disable(p, active, scene)
        records["removed"] = export(p, removed, "removed")
        guestbuild.write(root / "grove.json", records)


if __name__ == "__main__":
    main()
