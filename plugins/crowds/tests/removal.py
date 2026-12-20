"""Prove package isolation, rejected credentials, pinned runs and bare-engine behavior."""
from common import *
from build import PERMISSIONS
from os import environ

def empty(p):
    assert not p.call("plugin.package.list")["lock"]
    assert p.call("plugin.inspect")["plugins"]==[]
    assert not p.call("project.inspect")["game"]["play"].get("plugins")
    types=p.call("plugin.inspect",sdk="typescript")["host"]["simulation"]["files"]["extensions.d.ts"]
    assert 'extension(id:"crowds")' not in types

def bare(p,revision):
    # Public SDK fixtures supply a procedural character and a real navigation challenge.
    sys.path.insert(0,str(Path(environ['ENGINE_HOME'])/"tests/plugins"))
    from engine_fixture import sample
    from model_locomotion import robot
    prepared=p.call("models.prepare",base=revision,requestKey="robot",**robot())
    pose=p.call("models.pose",id="walker",clip="idle",seconds=.42,limit=2,
      animation=dict(locomotion=dict(mode="manual"),layers=[dict(clip="wave",mask="spine",weight=.6)]))["summary"]
    assert pose["layers"]==1 and pose["locomotion"]["plants"]==2,pose
    ops=json.loads(sample("navigation","json"))
    ops[0]["value"]["npc"]=dict(profiles={"scout":{"range":10,"fov":240}},
        agents={"courier":{"profile":"scout","targets":["crate"]}})
    source=sample("navigation","js").replace("return {actors, ui:",
        """const selected=f.npc.agents.courier.visible.length?"watch":"continue"
           f.state.decision=selected
           const npc={decisions:[{agent:"courier",selected}]}
           return {actors,npc, ui:""")
    ops.append(dict(op="script.set",id="game",source=source))
    rev=p.call("scene.patch",base=prepared["revision"],ops=ops,requestKey="core")["revision"]
    route=p.call("navigation.route",actor="courier",to=[4.25,0,.25])
    assert route["reachable"] and p.call("navigation.check",ticket=route["ticket"])["valid"]
    live=p.call("run.start",revision=rev,seat=0,requestKey="core-run")["run"]
    step=p.call("run.step",run=live,ticks=260,expectedTick=0,requestKey="core-step")
    data=p.call("play.inspect",run=live)["state"]
    assert data["phase"]=="arrived" and data["replans"]>=1 and data["stepped"] and data["decision"]
    actor=p.call("play.actors",run=live,id="courier",fields=["npc"])["rows"][0]
    assert actor["npc"]
    empty(p)
    return dict(walk=data,decision=actor["npc"],digest=step["digest"],pose=pose)

def verify():
    with gb.sandbox() as p:
        deny=p.call("plugin.package.install",path=str(ROOT),base=p.base,
            allow={"crowds":sorted(PERMISSIONS-{"body.actuate"})},requestKey="deny",reject="body.actuate")
        assert p.call("session.attach")["revision"]==p.base
        empty(p)
        rev=install(p)
        components=dict(Body=dict(kind="dynamic",gravityScale=0,shape=dict(type="sphere",radius=.28)),
            Extensions=dict(crowds=dict(Member=dict(group=1,id=1))))
        op=dict(op="create",id="visitor",at=[0,1,0],components=components)
        attached=p.call("scene.patch",base=rev,ops=[op],requestKey="bind")["revision"]
        live=p.call("run.start",revision=attached,seat=0,requestKey="live")["run"]
        p.call("run.step",run=live,ticks=3,expectedTick=0,requestKey="first")
        refused=p.call("plugin.package.remove",base=attached,id="crowds",requestKey="missing",
                       reject="missing simulation plugin")
        assert p.call("session.attach")["revision"]==attached
        clean=p.call("scene.patch",base=attached,ops=[dict(op="remove",entity="visitor")],requestKey="detach")
        off=p.call("plugin.package.remove",base=clean["revision"],id="crowds",requestKey="clean")
        assert p.call("run.step",run=live,ticks=5,expectedTick=3,requestKey="pinned")["tick"]==8
        empty(p)
        return dict(denied=deny["message"],missing=refused["issues"],pinnedTick=8,after=bare(p,off["revision"]))

if __name__=="__main__":print(json.dumps(verify(),indent=2))
