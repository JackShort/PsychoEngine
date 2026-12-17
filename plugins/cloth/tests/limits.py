"""Compare the cost planner, installed authoring module and actual impacts."""
from pathlib import Path
import math
import os
import sys
from numerics import ROOT, guestbuild, prepare, sheet, actor, probe, method, ZERO, concurrent
from verify import verify_sdk, PUBLIC_KIT, add
from installed import Author


def case(p, author, index, n, m, steps, iterations, count, edge):
    solver=dict(continuous=True, substeps=steps, iterations=iterations, contactBudget=128)
    names=["prop"+str(i) for i in range(count)]
    plain=dict(terrain=False, climate=ZERO, pressure=0, skin=0)
    fabric=dict(**plain, supports=names+[None]*(2-count))
    mesh=sheet(n,m)
    rig=prepare(mesh,fabric=fabric,solver=solver)
    spec=rig["records"]["Surface"]
    rows=[actor(rig)]
    xs=[.5535,.444] if edge else [.0625,-.191]
    for i,name in enumerate(names):
        at=[xs[i],2.5,-.2]
        rows.append(dict(id=name, at=at,
            components=dict(SupportStart=dict(tick=1,translation=at,rotation=[0,0,0,1])),
            body=dict(kind="dynamic",mass=.12,gravityScale=0,velocity=[0.,0.,24.],
                      shape=dict(type="capsule",halfHeight=.55,radius=.05))))
    planner=(ROOT/"examples/plan.psy").read_text()+"\nreturn clothPlan(ctx.input.items)"
    plan=p.call("script.run",source=planner,input=dict(items=dict(rig=rig["records"])),
                requestKey="cost-"+str(index))["result"]
    t=plan["totals"]
    assert t["contactCapacity"]==128 and t["vertices"]==spec["vertices"]
    info=dict(vertices=t["vertices"],triangles=spec["triangles"],substeps=steps,iterations=iterations,
              edge=edge,obstacles=count,planned=t["work"],preflight=plan)
    if not plan["ok"]:
        assert len(plan["errors"])==1
        diag=plan["errors"][0]
        assert diag["resource"]=="work" and diag["affected"]==["rig"]
        assert diag["requested"]==t["work"] and t["work"]>diag["capacity"]==3850000
        refusal=p.call("plugin.run", id="cloth", case=dict(ticks=2,entities=rows,gravity=ZERO),
                       reject="status 52")
        info["refusal"]=refusal["message"]
    else:
        report=probe(p,rows,2,[method(2,"budget"),method(2,"contacts"),method(2,"nodes")],gravity=ZERO)
        budget,hits,nodes=report["observed"]
        assert budget["work"]==t["work"]<3850000
        assert not hits["exhausted"] and hits["swept"]>0 and hits["residual"]<1e-5
        assert all(math.isfinite(v) for xyz in nodes["positions"] for v in xyz)
        info.update(fuel=[r["postPhysics"]["fuel"] for r in report["hooks"]],swept=hits["swept"],
                    maxResidual=hits["residual"],packet=report["channels"]["deformation"]["revision"])
    # The public creation tool must see the same limit independently. Check
    # both sides of the exact large-panel boundary with explicit references.
    if n==8 and steps in (2,3) and iterations==1:
        data=dict(mesh=mesh,fabric=fabric,solver=solver)
        if plan["ok"]:
            report=author.invoke("create",data)["report"]
            assert report["cost"]["work"]==t["work"] and not report["probeAvailable"]
            info.update(cooked=report["cost"]["work"])
        else:
            author.invoke("create",data,reject=f'work {t["work"]} exceeds 3850000')
            info.update(cookRefusal=author.rejected[-1])
    return info


def verify(p, target):
    revision=add(p,p.base,"install")
    author=Author(p)
    cases=[(4,4,1,2,1,False),(5,5,2,2,1,False),(6,6,2,1,2,False),(7,7,2,2,2,True),
           (8,9,1,2,2,False),(8,9,2,1,2,True),(8,9,3,1,2,False),(8,9,4,1,2,True),
           (8,9,4,2,2,False)]
    report=dict(package=author.lock,sdk=verify_sdk(Path(os.environ["ENGINE_HOME"]),PUBLIC_KIT),cases=[])
    for i,settings in enumerate(cases):
        result=case(p,author,i,*settings)
        report["cases"].append(result)
        guestbuild.write(target,report)
        print(settings,result["planned"],result.get("fuel",result.get("refusal")),flush=True)
    assert ["refusal" in x for x in report["cases"]]==[False]*6+[True]*3
    report["concurrent"]=concurrent(p)
    assert p.call("session.attach")["revision"]==revision
    guestbuild.write(target,report)


if __name__=="__main__":
    dest=Path(sys.argv[1]).resolve()
    assert not dest.exists()
    with guestbuild.sandbox() as project:
        verify(project,dest)
