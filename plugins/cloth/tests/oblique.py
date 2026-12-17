"""Independent short contact fan. Use tight high-resolution probes only."""
from math import cos,sin,isfinite
from pathlib import Path
import sys
from verify import guestbuild,add,PERMISSIONS,PUBLIC_KIT,verify_sdk
from numerics import ROOT, prepare, sheet, actor, probe, method, ZERO
from materials import annulus
import os

HOME=Path(os.environ["ENGINE_HOME"])


def sample(p,i,grid,steps,iterations,angle,radius,near):
    mesh=annulus() if not grid else sheet(*grid)
    cloth=prepare(mesh,fabric=dict(terrain=False,climate=ZERO,pressure=0,skin=0,supports=["left","right"]),
                 solver=dict(continuous=True,substeps=steps,iterations=iterations,contactBudget=128))
    spec=cloth["records"]["Surface"]
    trial=dict(vertices=spec["vertices"],triangles=spec["triangles"],steps=steps,iterations=iterations,
               angle=angle,radius=radius,near=near)
    planner=(ROOT/"examples/plan.psy").read_text()+"\nreturn clothPlan(ctx.input.items)"
    plan=p.call("script.run",source=planner,input=dict(items={"rig":cloth["records"]}),
                requestKey="probe-"+str(i))["result"]
    trial["planned"]=plan["totals"]["work"]
    q=[0,0,sin(angle*.5),cos(angle*.5)]
    rows=[actor(cloth)]
    for j,name in enumerate(("left","right")):
        x=[.5+radius-.001,.461][j] if near else [.066,-.212][j]
        at=[x,2.5,-.2]
        rows.append(dict(id=name,at=at,rotation=q,
            components=dict(SupportStart=dict(tick=1,translation=at,rotation=q)),
            body=dict(kind="dynamic",gravityScale=0,mass=.12,velocity=[0,0,24],
                 shape=dict(type="capsule",radius=radius,halfHeight=.55))))
    if not plan["ok"]:
        assert plan["errors"][0]["resource"]=="work"
        p.call("plugin.run",id="cloth",case=dict(ticks=1,entities=rows),reject="status 52")
        return dict(trial,status="refused")
    try:
        data=probe(p,rows,2,[method(2,"budget"),method(2,"contacts"),method(2,"nodes")],gravity=ZERO)
    except RuntimeError as err:
        return dict(trial,status="exhausted" if "all fuel consumed" in str(err) else "error",
                    diagnostic=str(err)[:400])
    b,c,n=data["observed"]
    assert b["work"]==trial["planned"]
    assert all(isfinite(q) for xyz in n["positions"] for q in xyz)
    return dict(trial,status="ok",contactLimit=c["exhausted"],swept=c["swept"],residual=c["residual"],
                peakFuel=data["peak"],packet=data["channels"]["deformation"]["revision"])


def main(destination):
    assert not destination.exists()
    sdk=verify_sdk(HOME,PUBLIC_KIT)
    with guestbuild.sandbox() as p:
        revision=add(p,p.base,"install")
        lock=p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
        report=dict(sdk=sdk,lock=lock,cases=[])
        for grid,steps,it in [((8,9),2,1),((8,8),2,2),((7,8),3,1),((7,7),3,1),(None,2,1)]:
            for angle,r,near in [(0.,.05,False),(.51,.062,False),(1.35,.14,False),(0.,.05,True)]:
                row=sample(p,len(report["cases"]),grid,steps,it,angle,r,near)
                report["cases"].append(row)
                guestbuild.write(destination,report)
                print(grid,steps,it,angle,r,near,row["planned"],row.get("peakFuel",row["status"]),flush=True)
        assert revision==p.call("session.attach")["revision"]
        assert {row["status"] for row in report["cases"]}<={"ok","refused"}


if __name__=="__main__":
    main(Path(sys.argv[1]).resolve())
