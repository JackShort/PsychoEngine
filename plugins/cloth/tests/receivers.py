"""Export a generated three-surface shadow and irradiance fixture."""
import argparse
from pathlib import Path
import json, os
from verify import ROOT, PERMISSIONS, PUBLIC_KIT, guestbuild, verify_sdk
from numerics import prepare, sheet, ZERO
from grouped import style

# The off-camera blocker covers all three samples, moves aside for one tick,
# then returns. Excluding it from GI isolates the cascaded shadow lookup.
GAME = """return {step(f){
  return {actors:{visor:{translation:[f.tick===9?15:0,3.85,1.60],snap:true}},
          camera:{eye:[0,1.75,5.2],target:[0,1.75,0],fov:32}}
}}"""
POSITIONS=[-1.37,0.,1.37]


def scene():
    play=dict(state={},sdk=dict(version=1,actorView="none",preserveF32=True),
              controls=dict(move=False, look=False))
    sky=dict(sun=[.04,.795,.605], sunStrength=2.8, sky=dict(brightness=.02,ambient=.1),
             clouds=0,fog=0,vegetation=0,wind=0)
    ops=[dict(op="game.set",field=k,value=v) for k,v in
         (("rules","game"),("environment",sky))]
    # Installing the package already populated play.plugins. Patch individual
    # settings to preserve that lock and every unrelated plugin in the project.
    ops.extend(dict(op="game.set",field="play."+k,value=v) for k,v in play.items())
    for component,field,value in [("Transform","translation",[0,1.75,5.2]),
                                  ("Camera","target",[0,1.75,0]),("Camera","fov",32)]:
        ops.append(dict(op="set",entity="camera",component=component,field=field,value=value))
    ops += [dict(op="terrain.configure",value=dict(form="void",water="dry")),
            dict(op="script.set",id="game",source=GAME),
            dict(op="create",id="visor",at=[0,3.85,1.6],
                 components=dict(Driver={},Visual=dict(kind="box",size=[5.5,1.65,.13],
                                                       color="#575767",gi=False)))]
    pale=[.45]*3
    air=dict(tint=pale, wind=ZERO, terrain=False, climate=ZERO)
    regular={"Fabric":dict(width=1.14,height=1.50,**air)}
    indexed=prepare(sheet(6,6,1.14,1.50), material=dict(preset="linen"),
                    attachments=[dict(id="top",group="rail")],fabric=air,
                    solver=dict(iterations=1,substeps=1))["records"]
    rack=dict(Garment=dict(style(0,0), offset=ZERO, dimensions=[1.14,1.50,.04,1.14],
                            tint=pale,trim=pale,wind=ZERO,damage=0))
    for x,ident,data in zip(POSITIONS,("panel","indexed","garment"),(regular,indexed,rack)):
        ops.append(dict(op="create",id=ident,at=[x,2.5,0],components=dict(Extensions={"cloth":data})))
    return ops


def generate(output,path=ROOT):
    home=Path(os.environ["ENGINE_HOME"])
    sdk=verify_sdk(home, PUBLIC_KIT)
    output.mkdir(parents=True)
    p=guestbuild.Project(output)
    modern=path==ROOT
    granted=PERMISSIONS if modern else PERMISSIONS-{"gpu.scene"}
    if modern:
        p.call("plugin.package.install",base=p.base,path=str(path),requestKey="deny",
               allow={"cloth":sorted(PERMISSIONS-{"gpu.scene"})},reject="gpu.scene")
        assert p.call("session.attach")["revision"]==p.base
    rev=p.call("plugin.package.install",base=p.base,path=str(path),requestKey="install",
               allow={"cloth":sorted(granted)})["revision"]
    package=p.call("plugin.package.list")["lock"]["cloth"]
    revision=p.call("scene.patch",base=rev,ops=scene(),requestKey="scene")["revision"]
    export=p.export(revision)
    assert sdk==verify_sdk(home,PUBLIC_KIT)
    result=dict(sdk=sdk,build=p.build,dist=str(export),positions=POSITIONS,modern=modern,
                lock=package["sha256"],permissionRefused=modern)
    guestbuild.write(output/"scene.json",result)
    print(json.dumps(result))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--baseline",type=Path,help="optional reviewed 0.5.4 package")
    args=parser.parse_args()
    generate(args.output.resolve(),args.baseline.resolve() if args.baseline else ROOT)
