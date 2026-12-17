"""Shared noisy cut geometry, bounded cutters and material precedence."""
from preparation import expect,recipe,PRESETS,pkey,plus,dot,scale,unit
from collections import defaultdict
import argparse
import math
import json
from pathlib import Path


def verify(pattern):
    cfg=dict(id="beam",source=dict(kind="box",size=[2.,1.,1.]),fracture=pattern)
    asset,plan=recipe.prepare(cfg)
    assert recipe.prepare(cfg,asset)[0]["hash"]==asset["hash"]
    report=asset["regions"]["beam"]["notes"][-1]
    assert report["vertices"]>0 and report["unpaired"]==0 and report["peakM"]<=.05
    assert abs(plan["volume"]["beam"]["relativeLoss"])<1.e-8
    interfaces=defaultdict(list)
    for name,row in asset["regions"]["beam"]["relief"].items():
        for f in recipe.load_faces(row):
            if f.section:
                assert len(f.corners)==3
                assert all(abs(dot(v.tangent,v.normal))<1e-7 for v in f.corners)
                interfaces[f.section,tuple(sorted(f.points))].append(f.corners[0].normal)
    assert len(interfaces)>=3*report["vertices"]
    for normals in interfaces.values():
        assert len(normals)==2 and dot(*normals)<-.99999
    return dict(id=asset["hash"],pattern=pattern,relief=report,triangles=len(interfaces),
                pieces=plan["physical"],loss=plan["volume"]["beam"]["relativeLoss"])


def material():
    element=dict(id="insert",source=dict(kind="box",size=[3,1,1]),material="ice",
                 fracture=dict(pattern="planar",spacing=1))
    cfg=dict(id="panel",regions=[element],clusters=[
        dict(id="pair",members=["insert.slab0","insert.slab1"],material="wood",
             properties=dict(resistance=.87)),dict(id="all",members=["pair","insert.slab2"],
                  material="brick",properties=dict(friction=.3))])
    region=recipe.prepare(dict(cfg,clusters=[]))[0]
    assert all(b["response"]["preset"]=="ice" for b in region["bonds"])
    nested=recipe.prepare(cfg)[0]
    wood,brick=sorted(nested["bonds"],key=lambda b:b["id"])
    assert wood["response"]["preset"]=="wood" and brick["response"]["preset"]=="brick"
    assert wood["strength"]==.87 and wood["thresholdSource"]=="cluster/pair"
    assert brick["response"]["origin"]["friction"]=="cluster/all"
    assert all(t["material"]=="end-grain" for t in nested["parts"]["insert.slab0"]["mesh"]["triangles"]
               if t["section"])
    edited=recipe.prepare(dict(cfg,edits={wood["id"]:dict(material="metal",threshold=.48)}),nested)[0]
    assert any(b["strength"]==.48 and b["response"]["preset"]=="metal" for b in edited["bonds"])
    cfg["clusters"][0]["material"]="ice"
    recipe.verified(nested)
    expect("join.exponent",recipe.prepare,dict(cfg,areaExponent=-1))
    return [region["hash"],nested["hash"],edited["hash"]]
if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--seeds",type=int,default=8)
    args.add_argument("--out",type=Path)
    opt=args.parse_args()
    experiments=[
        dict(pattern="planar",spacing=1.,surfaceNoise=.05),
        dict(pattern="custom",planes=[dict(points=[[0,0,0],[0,1,0],[0,0,1]])],
             extent=[[-.4,-1,-1],[.4,1,1]],surfaceNoise=.04)]
    experiments.extend(dict(pattern="directional",count=8,seed=i,surfaceNoise=.035)
                       for i in range(opt.seeds))
    result=dict(materials=material(),runs=list(map(verify,experiments)))
    assert result["runs"][1]["pieces"]==4
    print(len(experiments),"complementary relief cases, largest relative volume loss",
          max(abs(case["loss"]) for case in result["runs"]))
    if opt.out:
        opt.out.write_text(json.dumps(result,indent=2)+"\n")
