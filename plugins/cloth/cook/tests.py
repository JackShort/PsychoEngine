"""Geometry tests plus an installed-guest physics check on the same records."""
import argparse
from copy import deepcopy
import json
import math
from pathlib import Path
import sys

from example import cape,curved,net,sheet
from fabric import bind, prepare, preview,stable
from topology import Mesh,parse_obj,require

HERE=Path(__file__).resolve().parent
QUARTER_TURN=90.
WOOL={"preset":"wool"}
DEFORM={"climate":[0,0,0],"pressure":0,"advection":0,"terrain":False}
MOUNTS=[dict(id="neck",group="collar"),dict(id="clasp",group="clasp")]


def rejects(asset,code,**kwargs):
    result=preview(asset,**kwargs)
    assert not result["ok"] and result["error"]["code"]==code, result
    return result["error"]


def irregular():
    source=cape()
    reports=[]
    for k in (98,122):
        options=dict(simulation=dict(triangles=k),material=WOOL,attachments=MOUNTS)
        r=prepare(source,**options)
        assert r==prepare(source,**options)
        assert r["report"]["simulation"]["loops"]==2
        assert r["report"]["source"]["splitUV"]
        assert r["report"]["source"]["renderVertices"]==208
        assert r["report"]["counts"]["triangles"]==k
        assert r["report"]["mapping"]["maxRestErrorM"]<=.001
        assert r["report"]["mapping"]["unmapped"]==0
        assert r["ids"]["attachments"]["clasp"]==stable("clasp")
        assert "neck" in r["ids"]["attachments"] and "hem" in r["ids"]["groups"]
        assert bind(r,"coat")["value"]["cloth"]["Surface"]["triangles"]==k
        reports.append(preview(source,**options))
    return reports


def validate():
    cases=[]
    m=sheet()
    m["triangles"][19]=[12,12,13]
    diag=rejects(m,"face.degenerate")
    assert diag["sourceFace"]==19
    cases.append(diag)
    m=sheet()
    m["triangles"][0].reverse()
    cases.append(rejects(m,"face.winding"))
    m=sheet()
    m["triangles"].append([6,1,9])
    m["panels"].append("panel")
    cases.append(rejects(m,"edge.nonmanifold"))
    cases.append(rejects(cape(),"reduce.protected",simulation=dict(triangles=8)))
    cases.append(rejects(net(),"bind.holes",simulation=sheet()))
    cases.append(rejects(sheet(),"anchor.node",attachments=[dict(id="pin",group="rail",bone="missing")]))
    cases.append(rejects(sheet(),"anchor.multiple",attachments=[
        dict(id="pin",group="rail"),dict(id="pin2",vertices=["0_0"])]))
    cases.append(rejects(sheet(),"map.forbidden",maps=[
        dict(property="warp",value=.2,expression="unsupported(x)")]))
    cases.append(rejects(sheet(),"material.ambiguous",maps=[
        dict(property="warp",value=.2),dict(property="warp",value=.1)]))
    return cases
def maps():
    asset=sheet(4,4)
    mesh=Mesh(asset)
    maps=[dict(property="bend",value=.001,expression="x < 0"),
          dict(property="weft",value=.0001,group="hem"),
          dict(property="density",value=.7,texture=[[0,1],[0,1]]),
          dict(property="friction",value=.95,vertices=["3_1"]),
          dict(property="damping",value=3.,sphere=[0,-.5,0,.27])]
    result=prepare(asset,material=WOOL,maps=maps)
    textile=result["records"]["Textile"]
    assert abs(sum(textile["mass"])-.525)<1e-7
    for i,(a,b,c,d) in enumerate(mesh.hinges):
        x=mesh.points[a][0]+mesh.points[b][0]
        assert math.isclose(textile["bend"][i],.001 if x<0 else .20,abs_tol=1e-9)
    assert textile["fabric"][mesh.index["3_1"]][2]==.95
    assert result["report"]["maps"][1]["selected"]==4
    return result["report"]["maps"]


def installed(p,asset,ticks,calls,gravity=(0,-9.81,0)):
    case=dict(ticks=ticks,gravity=gravity,terrain=dict(form="flat",water="dry"),
              entities=[dict(id="coat",at=[0,3,0],components=asset["records"])],
              calls=[dict(tick=t,method=m,args=dict(target="coat",**a)) for t,m,a in calls])
    report=p.call("plugin.run",id="cloth",case=case)["report"]
    assert report["tick"]==ticks
    return [row["result"] for row in report["methods"]]
def stretch(p,axis,grain):
    asset=sheet(3,3)
    group="rail" if axis==1 else "left"
    asset["groups"]["left"]=[f"0_{j}" for j in range(4)]
    material=dict(preset="wool",grain=grain,warp=.000001,weft=.015,shear=.007)
    data=prepare(asset,fabric=DEFORM,material=material,attachments=[dict(id="pin",group=group)])
    nodes,budget=installed(p,data,60,[(60,"nodes",{}),(60,"budget",{})],
                            [0,-9.81,0] if axis==1 else [9.81,0,0])
    assert abs(budget["mass"]-.35)<.00035
    pts=nodes["positions"]
    def v(i,j):return pts[data["ids"]["nodes"][f"{i}_{j}"]][axis]
    reach=sum((v(i,0)-v(i,3) if axis==1 else v(3,i)-v(0,i)) for i in range(4))*.25
    return dict(mass=budget["mass"],extension=reach-1,axis=axis,grain=grain)
def seam_test(p):
    source=curved()
    data=prepare(source,material=WOOL,fabric=DEFORM,attachments=[
        dict(id="port",group="port"),dict(id="starboard",group="starboard")])
    weld=stable("curved")
    plan=[(2,"budget",{}),(3,"cut",dict(first=3,last=5,seam=weld)),
          (15,"nodes",{}),(15,"events",{}),(15,"budget",{})]
    start,opened,nodes,events,end=installed(p,data,15,plan)
    assert opened["accepted"] and start["mass"]==end["mass"] and abs(end["mass"]-.35)<.00035
    assert events["count"]==3 and sorted(events["segments"][:3])==[3,4,5],events
    assert events["seams"][:3]==[weld]*3
    record=data["records"]
    v=record["Surface"]["vertices"]
    split=len(source["ids"])//2
    links=record["Surface"]["links"]
    assert all((a<split)==(b<split) for a,b in zip(links[::2],links[1::2]))
    return dict(weld=weld,vertices=v,kg=end["mass"],opened=events["segments"][:3],
                ticks=events["timestamps"][:3],nodes=nodes["count"])


def dynamic(p):
    rows=[stretch(p,i,g) for i in [0,1] for g in [0,90]]
    h0,h90,v0,v90=[x["extension"] for x in rows]
    assert h0>5*h90 and v90>5*v0
    details=[]
    for k in (98,122):
        asset=prepare(cape(),simulation={"triangles":k},material=WOOL,attachments=MOUNTS)
        nodes,budget=installed(p,asset,5,[(5,"nodes",{}),(5,"budget",{})])
        assert abs(sum(nodes["mass"])-asset["report"]["massKg"])<1.e-5
        assert budget["renderVertices"]==208 and budget["triangles"]==k
        assert budget["binding"]==asset["records"]["Surface"]["binding"]
        details.append(budget)
    return dict(capes=details,stretch=rows,curved=seam_test(p))
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--installed",action="store_true",help="Include real guest and material response")
    args=parser.parse_args()
    args.output.mkdir(exist_ok=False,parents=True)
    report=dict(cape=irregular(),errors=validate(),maps=maps())
    assert len(Mesh(net()).loops)==5
    imported=parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nf -3/1 -2/2 -1/3\n")
    assert preview(imported)["report"]["source"]["areaM2"]==.5
    if args.installed:
        sys.path.insert(0,str(HERE.parents[2]/"tools"))
        import guestbuild as gb
        import assemble
        with gb.sandbox() as p:
            assemble.install(p,["cloth"])
            report["lock"]=p.call("plugin.package.list")["lock"]["cloth"]
            report["simulation"]=dynamic(p)
    def write(name,data):
        (args.output/name).write_text(json.dumps(data,indent=2,allow_nan=False)+"\n")
    write("report.json",report)
    write("cape.json",cape())
    write("recipe.json",dict(source="cape.json",simulation=dict(triangles=98),
         material=WOOL,attachments=MOUNTS,maps=[dict(property="bend",value=.05,expression="x < 0")]))
    write("curved.json",curved())
    write("net.json",net())
    print("Two cape densities, nine rejections, five selection maps, OBJ import, net and",
          "installed material, grain and seam checks" if args.installed else "authoring only")


if __name__=="__main__":
    main()
