"""Exercise grant rejection, dependency failure and clean uninstall.

Only temporary blank projects are ever changed. Each negative check verifies
that its previous revision, including any pinned running game, still works.
"""
import json
from assembly import resolve
from build import GRANTS, ROOT, guestbuild, install
from dynamics import near


def assert_empty(p):
    assert not p.call("plugin.package.list")["lock"]
    assert p.call("plugin.inspect")["plugins"]==[]
    assert not p.call("project.inspect")["game"]["play"].get("plugins")
    types=p.call("plugin.inspect",sdk="typescript")["host"]["simulation"]["files"]["extensions.d.ts"]
    assert 'extension(id:"vehicles")' not in types


def core_fixture(p,base):
    # Ground is at -2 m. A floating ball and two spheres connected by a
    # distance joint move independently of an ordinary sphere on dry ground.
    def ball(name,at,**kwargs):
        return dict(op="create",id=name,at=at,components=dict(
          Body=dict(canSleep=False,shape=dict(type="sphere",radius=.4),**kwargs)))
    joint=dict(a="post",b="bob",kind=dict(type="distance",distance=1.2))
    ops=[dict(op="game.set",field="play",value={"physics":{"joints":[joint]},"state":{},"sdk":{"version":1}}),
         dict(op="terrain.configure",value=dict(form="flat",elevation=-2,water="dry")),
         dict(op="water.configure",value=dict(bodies=[dict(id="pool",kind="lake",
             center=[0,0],radius=[5,5],height=0,flow=[.24,0],drag=5)])),
         ball("post",[9,4,0],kind="static"),ball("bob",[9,2.8,0],velocity=[0,0,1.4]),
         ball("buoy",[0,2.2,0],buoyancy=2),ball("drop",[-9,3,0])]
    rev=p.call("scene.patch",base=base,ops=ops,requestKey="generic")["revision"]
    run=p.call("run.start",revision=rev,seat=0,requestKey="bare")["run"]
    step=p.call("run.step",run=run,ticks=240,expectedTick=0,requestKey="settle")
    positions={row["id"]:row["translation"] for row in p.call("play.actors",run=run)["rows"]
               if row["id"] in {"post","bob","buoy","drop"}}
    near(sum((x-y)**2 for x,y in zip(positions["post"],positions["bob"])),1.44,.012)
    near(positions["drop"][1],-1.6,.01)
    near(positions["buoy"][1],0,.03)
    assert positions["buoy"][0]>.35
    assert_empty(p)
    return dict(ticks=step["tick"],digest=step["digest"],positions=positions)


def run():
    with guestbuild.sandbox() as p:
        deny=p.call("plugin.package.install",path=str(ROOT),base=p.base,
            allow={"vehicles":sorted(GRANTS-{"body.actuate"})},requestKey="deny",reject="body.actuate")
        assert p.call("session.attach")["revision"]==p.base
        assert_empty(p)
        install(p)
        v=resolve(p,dict(preset="coupe"),"bind",action="bind",at=[0,.72,0])
        assert v["ok"],v
        live=p.call("run.start",revision=v["project"],seat=0,requestKey="live")["run"]
        p.call("run.step",run=live,ticks=3,expectedTick=0,requestKey="first")
        refused=p.call("plugin.package.remove",base=v["project"],id="vehicles",requestKey="missing",
                       reject="missing simulation plugin")
        assert p.call("session.attach")["revision"]==v["project"]
        assert p.call("run.step",run=live,ticks=3,expectedTick=3,requestKey="second")["tick"]==6
        # Drop the scene dependency, then its package. The pinned run above
        # must still be reproducible while new builds are entirely guest-free.
        edit=p.call("scene.patch",base=v["project"],ops=[dict(op="remove",entity=v["actor"])],
                    requestKey="unbind")
        off=p.call("plugin.package.remove",base=edit["revision"],id="vehicles",requestKey="clean")
        assert_empty(p)
        assert p.call("run.step",run=live,ticks=3,expectedTick=6,requestKey="third")["tick"]==9
        result=core_fixture(p,off["revision"])
        result.update(denied=deny["message"],missing=refused["issues"],liveTick=9,remaining=[])
        print(json.dumps(result,indent=2))


if __name__=="__main__":
    run()
