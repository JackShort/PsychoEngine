"""Reproduce contact saturation and an explicit recovery without reducing density.

Use a fresh output directory. No active project or external assets are used.
"""
import json
import math
import os
from pathlib import Path
import sys

from installed import Author
from materials import annulus
from numerics import actor, method, prepare, probe, ROOT, ZERO
from verify import add, guestbuild, verify_sdk, PUBLIC_KIT

PLAN=ROOT/"examples/plan.psy"
BINDER=ROOT/"examples/bind.psy"
IMPACTS=((0.,.05),(.51,.062),(1.35,.14))
RESERVE="\nreturn await clothReserve(ctx.input.rows,ctx.input.ceilings,ctx.input.options)"


def input_rows(budget,angle,radius,velocity=24.):
    recipe=dict(mesh=annulus(),
        fabric=dict(terrain=False,climate=ZERO,pressure=0,skin=0,supports=["left","right"]),
        solver=dict(continuous=True,substeps=2,iterations=1,contactBudget=budget))
    asset=prepare(recipe["mesh"],fabric=recipe["fabric"],solver=recipe["solver"])
    q=[0,0,math.sin(angle*.5),math.cos(angle*.5)]
    rows=[actor(asset)]
    for x,name in ((.066,"left"),(-.212,"right")):
        at=[x,2.5,-.2]
        rows.append(dict(id=name,at=at,rotation=q,
            components=dict(SupportStart=dict(tick=1,translation=at,rotation=q)),
            body=dict(kind="dynamic",gravityScale=0,mass=.12,velocity=[0,0,velocity],
                 shape=dict(type="capsule",radius=radius,halfHeight=.55))))
    return recipe,asset,rows


def sample(p,budget,angle,radius):
    _,asset,rows=input_rows(budget,angle,radius)
    launch=probe(p,rows,1,[],gravity=ZERO)
    result=probe(p,rows,2,[method(2,n) for n in ("budget","contacts","nodes")],gravity=ZERO)
    b,c,nodes=result["observed"]
    spec=asset["records"]["Surface"]
    render=asset["records"]["Render"]
    assert spec["vertices"]==96 and spec["triangles"]==160
    assert render["vertices"]==96 and render["triangles"]==160
    assert b["work"]<=3850000 and asset["report"]["mapping"]["maxRestErrorM"]<=.001
    assert c["contactLimit"]==b["contactLimit"]==budget==c["hits"]+c["remaining"]
    assert c["requested"]==c["hits"]+c["exhausted"]
    if c["exhausted"]:
        assert c["rejections"]>0 and c["firstRejected"]<96 and c["remaining"]==0
        assert b["requested"]==c["requested"] and b["capacity"]==budget and b["limitation"]==4
    else:
        assert c["rejections"]==b["requested"]==b["capacity"]==b["limitation"]==0
    return dict(vertices=96,triangles=160,renderVertices=96,renderFaces=160,
        mapping=asset["report"]["mapping"],mass=asset["report"]["massKg"],
        substeps=b["substeps"],iterations=b["iterations"],angle=angle,radius=radius,
        residual=c["residual"],swept=c["swept"],hits=c["hits"],exhausted=c["exhausted"],
        peakFuel=result["peak"],budget=budget,work=b["work"],
        diagnostics={k:v for k,v in c.items() if k!="depth"},
        start=[r["at"] for r in rows[1:]],entities=[launch["entities"][key] for key in ("left","right")],
        rest=spec["rest"][:96],positions=nodes["positions"][:96],faces=spec["faces"][:480],
        packet=result["channels"]["deformation"]["revision"])


def reserve(p,rows,limit,key,ticks=2):
    base=p.call("session.attach")["revision"]
    result=p.call("script.run",source=PLAN.read_text()+RESERVE,requestKey=key,input=dict(
        rows=rows,ceilings=dict(rig=limit),options=dict(observeTicks=ticks,gravity=ZERO,
        terrain=dict(form="flat",water="dry"))))["result"]
    assert p.call("session.attach")["revision"]==base
    return result


def project(p,rev):
    # Build only the owners and the same two supports. The binder refuses
    # the 128-contact draft before attempting to change the existing actor.
    _,_,rows=input_rows(128,*IMPACTS[-1])
    options=dict(observeTicks=3,terrain=dict(form="flat",water="dry"))
    ops=[dict(op="game.set",field="rules",value="game"),
         dict(op="game.set",field="play.sdk",value=dict(version=1,actorView="none",preserveF32=True)),
         dict(op="game.set",field="play.controls",value=dict(move=False,look=False,actions=[])),
         dict(op="game.set",field="play.state",value={}),
         dict(op="terrain.configure",value=options["terrain"]),
         dict(op="script.set",id="game",source="return {step(f){return {}}}"),
         dict(op="create",id="rig",at=rows[0]["at"],components={})]
    for row in rows[1:]:
        ops.append(dict(op="create",id=row["id"],at=row["at"],
            components=dict(Transform=dict(rotation=row["rotation"]),Body=row["body"],
                            Extensions=dict(cloth=row["components"]))))
    before=p.call("scene.patch",base=rev,ops=ops,requestKey="blank-scene")["revision"]
    source=PLAN.read_text()+"\n"+BINDER.read_text()
    def bind(key):
        return p.call("script.run",source=source,requestKey=key,
                      input=dict(entities=rows,probe=options,commit=True))["result"]
    stopped=bind("too-few")
    assert not stopped["ok"] and stopped["errors"][0]["resource"]=="contacts",stopped
    assert p.call("session.attach")["revision"]==before
    rows[0]["components"]["Surface"]["contactBudget"]=256
    accepted=bind("authorized")
    assert accepted["ok"],accepted
    after=accepted["revision"]
    assert after!=before and p.call("session.attach")["revision"]==after
    start=p.call("run.start",revision=after,seat=0,requestKey="play")
    handle=start["run"]
    def measure(a,b,key):
        step=p.call("run.step",run=handle,expectedTick=a,ticks=b-a,requestKey=key)
        assert step["tick"]==b and not step.get("error"),step.get("error")
        view=p.call("play.inspect",run=handle,extensionQueries=[
            dict(plugin="cloth",method="contacts",args=dict(target="rig"))])
        c=view["extensionQueries"]["rows"][0]["value"]
        assert c["ready"] and c["tick"]==b and c["remaining"]+c["hits"]==256 and not c["exhausted"]
        assert c["rejections"]==0
        assert view["digest"]==step["digest"]==p.call("play.inspect",run=handle)["digest"]
        return dict(tick=b,hits=c["hits"],residual=c["residual"],digest=step["digest"],
                    deformation=view["extensions"]["cloth"]["channels"]["deformation"]["revision"])
    impact=measure(0,1,"impact")
    assert impact["hits"]>128 and impact["residual"]<1e-5
    snap=p.call("run.snapshot",run=handle,expectedTick=1,requestKey="checkpoint")["snapshot"]
    end=measure(1,8,"continue")
    p.call("run.restore",run=handle,snapshot=snap,expectedTick=8,requestKey="resume")
    assert end==measure(1,8,"resumed")
    p.call("run.seek",run=handle,expectedTick=8,tick=0,requestKey="back")
    assert impact==measure(0,1,"second-impact") and end==measure(1,8,"replay")
    return dict(before=before,after=after,stopped=stopped["errors"],accepted=accepted["probe"],
                first=impact,last=end,restored=True,replayed=True)


def qualify(out):
    out.mkdir()
    file=out/"dense.json"
    sdk=verify_sdk(Path(os.environ["ENGINE_HOME"]),PUBLIC_KIT)
    with guestbuild.sandbox() as p:
        rev=add(p,p.base,"install")
        author=Author(p)
        output=dict(package=author.lock,sdk=sdk,cases=[],baseline=[],reserves=[])
        for i,(angle,radius) in enumerate(IMPACTS):
            low=sample(p,128,angle,radius)
            high=sample(p,256,angle,radius)
            assert low["exhausted"] and low["residual"]>.1
            assert not high["exhausted"] and high["hits"]>128 and high["residual"]<1e-5
            assert low["rest"]==high["rest"] and low["faces"]==high["faces"] and low["mass"]==high["mass"]
            assert high["work"]-low["work"]==128*3200
            _,_,rows=input_rows(128,angle,radius)
            result=reserve(p,rows,256,"reserve-"+str(i))
            assert result["ok"] and not result["before"]["ok"] and result["after"]["ok"]
            assert result["changes"]==[dict(target="rig",previous=128,contactBudget=256)]
            failure=result["before"]["errors"][0]
            assert failure["requested"]==129 and failure["capacity"]==128 and failure["affected"]==["rig"]
            assert result["after"]["contacts"][0]["hits"]==high["hits"]
            assert result["after"]["totals"]["work"]==high["work"]
            output["baseline"].append(low)
            output["cases"].append(high)
            output["reserves"].append(result)
            guestbuild.write(file,output)
            print(angle,high["hits"],high["work"],high["peakFuel"],flush=True)
        for limit in (127,129,257):
            retry=reserve(p,rows,limit,"refuse-"+str(limit))
            assert not retry["ok"] and not retry["changes"]
        recipe,_,good=input_rows(256,*IMPACTS[-1])
        ok=reserve(p,good,256,"adequate",ticks=10)
        assert ok["ok"] and not ok["changes"] and ok["before"]["ok"]
        assert not reserve(p,good,256,"horizon",ticks=13)["ok"]
        assert not reserve(p,good,256,"empty",ticks=0)["ok"]
        cost=author.invoke("create",recipe)["report"]["cost"]
        assert cost["work"]==high["work"] and cost["contactCapacity"]==256
        recipe["solver"]["iterations"]=2
        author.invoke("create",recipe,reject="exceeds 3850000")
        good[0]["components"]["Surface"]["iterations"]=2
        refused=reserve(p,good,256,"over-work")
        assert not refused["ok"] and refused["before"]["errors"][0]["resource"]=="work"
        p.call("plugin.run",id="cloth",case=dict(ticks=1,entities=good),reject="status 52")
        assert p.call("session.attach")["revision"]==rev
        output["installedCost"]=cost
        output["rejectedWork"]=refused
        output["project"]=project(p,rev)
        guestbuild.write(file,output)


if __name__=="__main__":
    qualify(Path(sys.argv[1]).resolve())
