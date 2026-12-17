"""Author, cook, verify and export one or all of the baked study landscapes."""
import argparse
from habitat import *

SCENES = ("woodland","jungle","meadow","alien")


def recipe(scene):
    cfg=dict(id="survey",biome=scene,seed=171033,bounds=[-28,-34,28,20],cellM=28,
             rules=dict(maxSlopeDeg=36,roadClearanceM=.55))
    if scene in ("woodland", "meadow"):
        from authoring.population import BIOMES
        from copy import deepcopy
        cfg["book"]=deepcopy(BIOMES)
        cfg["book"]["layers"]["cover"].update(spacingM=.41, scale=[.80,1.45])
        cfg["book"]["biomes"]["woodland"][3].update(densityHa=3350)
        cfg["book"]["biomes"]["meadow"][1].update(spacingM=.37)
    if scene=="woodland":
        cfg.update(roads=[dict(width=2.15,points=[[2,20],[1,11],[-1,4],[-3,-1],[-2,-9],[4,-17],[5,-34]])],
                   blend=dict(axis="x",atM=12,widthM=10,neighbour="meadow"),density=.81,
                   landmarks=[dict(at=[-6.5,2],species="valley-oak",key="guardian",layer="canopy",scale=1.15),
                              dict(at=[6,-2],species="alder",key="streamside",layer="canopy",scale=1.08)])
    if scene=="jungle":
        cfg.update(density=1.08,streams=[dict(width=5.9,points=[[-4,20],[6.8,-34]])],
                   landmarks=[dict(at=[-6.6,2],species="coconut",key="fronds",layer="canopy",scale=1.14),
                              dict(at=[8.4,-3],species="kapok",key="giant",layer="canopy",scale=.97)])
    if scene=="meadow":
        cfg.update(biome="pine",density=1.1,blend=dict(axis="z",atM=-18,widthM=9,neighbour="meadow"),
                  roads=[dict(width=1.08,points=[[2,20],[1,11],[4,5],[2,-3],[-6,-10],[-9,-18],[-7,-34]])])
    if scene=="alien":
        cfg.update(density=1.07,landmarks=[
            dict(at=[-6.2,3],species="lumen",key="bell",layer="canopy",scale=1.2),
            dict(at=[8.6,2],species="lumen",key="east",layer="canopy",scale=1.13)])
    return cfg


def build(folder, scene):
    cfg=recipe(scene)
    road=cfg.get("roads",[None])[0]
    ws = init(folder,scene,road)
    pop = assets(ws,cfg)
    plan=pop.preview(cfg)
    save(folder/"plan.json",plan)
    print(scene,plan["counts"],"conflicts",plan["conflicts"],flush=True)
    receipt=pop.commit(plan,"vegetation/"+scene)
    assert receipt["revision"]==ws.base and not plan["unmatched"]
    save(folder/"receipt.json",receipt)
    result=render(ws,scene)
    save(folder/"exports.json",[result])
    print(scene,result["build"],flush=True)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    ap.add_argument("scenes",nargs="*")
    args=ap.parse_args()
    for name in args.scenes or SCENES:
        assert name in SCENES
        build(args.out.resolve()/name,name)
