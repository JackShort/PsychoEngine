"""Cook the twelve related oaks with public PS and export two lighting setups."""
import argparse
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from authoring.workshop import Workshop, digest, save, visuals
from build import guestbuild
from bindings import mesh_check, imported

SDK = Path(os.environ["ENGINE_HOME"])
SCENE = (SDK / "examples/programs/lib/scene.psy").read_text()


def proof(workshop, full):
    p = workshop.client
    variants = range(4 if full else 1)
    ages = [.2, .5, 1] if full else [1]
    specimens = []
    curves = {}
    for variant in variants:
        for age in ages:
            opts = dict(variant=variant, age=age, premium=True)
            plant = workshop.generate("valley-oak", **opts)
            key = plant["name"]
            print(key, plant["specimen"], age, plant["stats"]["triangles"], flush=True)
            assert plant["stats"]["roots"]==8 and plant["stats"]["maxRootError"]<1e-5
            assert all(ref["rig"]["unweighted"] == 0 for ref in plant["refs"].values())
            assert all(ref["rig"]["quantizedSum"] == 255 for ref in plant["refs"].values())
            if full:
                cooked = workshop.generate("valley-oak", repeat=True, **opts)
                assert cooked == plant["geometry"]
            curves.setdefault(variant, []).append(plant["stats"]["branches"])
            specimens.append(dict(id=key, age=age, variant=variant, visuals=visuals(plant),
                                  bounds=plant["bounds"], specimen=plant["specimen"],
                                  hash=plant["geometry"], triangles=plant["stats"]["triangles"]))
    assert all(len(set(counts))==len(counts) for counts in curves.values())
    assert len({s["hash"]["wood"] for s in specimens}) == len(specimens)
    source = workshop.generate("valley-oak", age=1, variant=0, premium=True)
    mesh_check(workshop,source)
    imported(workshop)
    flowers = workshop.generate(dict(id="valley-oak", template="broadleaf", flowers=dict(density=.38)),
                                dry_run=True, age=1, variant=0, premium=True)
    assert digest(source["skeleton"]) == digest(flowers["skeleton"]) and flowers["stats"]["blossoms"]>0
    obstacles = [dict(min=[2.35, .16, -5], max=[6, 11, 5])]
    branch_test = workshop.generate("valley-oak", age=.8, variant=0,
                                   slope=[.18, -.11], obstacles=obstacles, dry_run=True, premium=True)
    assert branch_test["stats"]["maxRootError"] < .0001
    assert branch_test["stats"]["shortened"] + branch_test["stats"]["pruned"] > 0
    test = workshop.run("""
const s=vegetation.generate(vegetation.species(ctx.input.book,"valley-oak"),ctx.input.options)
for(const line of s.skeleton) for(let i=1;i<line.path.length;i++)
  if(!vegetation.clear(line.path[i-1],line.path[i],line.radii[i-1],ctx.input.options.obstacles))return line.key
return null
""", dict(book=workshop.book,options=dict(age=.8,variant=0,slope=[.18,-.11],obstacles=obstacles,premium=True)))
    assert test is None, test
    save(workshop.folder / "slope.json", branch_test)
    save(workshop.folder / "stats.json", dict(workshop.stats(), ageBranches=curves,
         trunkBefore=digest(source["skeleton"]), trunkAfter=digest(flowers["skeleton"]),
         obstacles=obstacles, branchClear=True))
    for i,item in enumerate(specimens):
        item["at"] = [0, 0, 0]
        item["tick"] = i*60+30
    return specimens


def scene(workshop, rows, setup):
    p=workshop.client
    s0 = setup=="amber"
    sun=[-.52,.4,.72] if s0 else [.34,.34,-.89]
    env=dict(sun=sun, sunStrength=4.7 if s0 else 5.2, wind=.44, clouds=.13, exposure=.95,
             fog=.61, waterY=-1, vegetation=0)
    if s0:
        script = """
const terrain={form:"flat",water:"dry",elevation:0,turf:"#857c4b",trail:"#ae8556"}
const {environment,rows}=ctx.input
const play={state:{specimen:0},controls:{move:false,look:false,actions:[]},sdk:{version:1}}
begin("Crown study","Compare related specimens in world metres.",environment,play,
      [3,10,33],[0,10,0],44,terrain)
for(const row of rows)for(const [k,visual] of Object.entries(row.visuals))shape(row.id+"-"+k,row.at,visual,{Driver:{}})
route("idle",12,[],{})
return await assemble()
"""
        gameplay="const ids="+json.dumps([r["id"] for r in rows])+"""
function step(f){
 const i=Math.floor((f.tick-1)/60)%ids.length,s=f.state,actors={}
 if(f.tick===1||i!==s.specimen){
   s.specimen=i
   for(let k=0;k<ids.length;k++)for(const suffix of ["-wood","-crown"])actors[ids[k]+suffix]={visible:k===i}
 }
 return {state:s,actors}
}
return {step}
"""
        edit=workshop.run(script,dict(gameplay=gameplay,
                     environment=env,rows=rows), "studio",lib=SCENE)
    else:
        edit=p.call("scene.patch",base=workshop.base,ops=[dict(op="game.set",field="environment",value=env)],
                    requestKey="light/rim")
    workshop.base=edit["revision"]
    dest=p.export(workshop.base,setup)
    return dict(light=setup,env=env,build=p.build,revision=workshop.base,export=str(dest))


def main():
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    ap.add_argument("--quick", action="store_true")
    args=ap.parse_args()
    folder=args.out.resolve()
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder,"oaks")
    ws=Workshop(p,folder)
    ws.materials(("bark","broad"))
    rows=proof(ws,not args.quick)
    exports=[scene(ws,rows,light) for light in (["amber"] if args.quick else ["amber","rim"])]
    save(folder/"species.json",dict(specimens=rows,exports=exports))
    if not args.quick:
        from continuity import continuity
        continuity(ws)
        from refinement import qualify
        qualify(ws, rows)
    print("builds",[(x["light"],x["build"]) for x in exports])


if __name__=="__main__":
    main()
