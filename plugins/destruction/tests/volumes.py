"""Library geometry stays in the authored frame across public host fits."""
from game import *
from bind import rotate
from solid import Problem,plus,digest
import math
import subprocess


def block(name,centre,density=1000):
    return dict(id=name,source=dict(kind="box",size=[1,1,.5],centre=centre),
                pivot=[2.71,.86,1.44],properties=dict(density=density))


def beam():
    return dict(id="rail",material="metal",
                regions=[block("inner",[0,0,0]),block("outer",[1,0,0],3000)],
                joins=[dict(id="seam",first="inner",second="outer",normal=[1,0,0],
                            centre=[.5,0,0],area=.5)],
                anchors=[dict(group="inner")])


def check_fit(p,db):
    asset,_=prepare(db)
    before=digest(asset)
    q=[0,math.sin(.46),0,math.cos(.46)]
    opts=dict(rest=[1,3,2],rotation=q,collision="convex")
    rev=p.call("session.attach")["revision"]
    b=binding(asset,shape_call=p.call,**opts)
    assert digest(b)==digest(binding(asset,shape_call=p.call,**opts))
    assert before==digest(asset)
    assert rev==p.call("session.attach")["revision"]
    d=b["publication"]["rail.piece3"]
    assert math.dist(d["pivot"],[.5,0.,0.])<1e-6
    assert math.dist(d["centre"],[.75,0.,0.])<1e-6
    assert abs(d["mass"]-2000)<1e-6
    assert math.dist(plus(d["pivot"],rotate(d["rotation"],d["centerOfMass"])),d["centre"])<1e-6
    body=b["actors"]["rail.piece3"]
    assert math.dist(plus(body["at"],rotate(body["rotation"],d["centerOfMass"])),
                     plus(opts["rest"],rotate(q,d["centre"])))<1e-6
    planned=b["records"]["rail"]["Collection"]
    assert planned["holderFrames"]
    for i,name in enumerate(b["anchors"]):
        assert planned["holderPivot"][i]==b["publication"][name]["pivot"]
        assert planned["holderRotation"][i]==b["publication"][name]["rotation"]
    for key,item in b["publication"].items():
        assert item["shape"]["type"]=="convex" and item["fit"]["faces"]==6
        assert abs(item["excessRatio"])<2e-6
        corners=[plus(item["pivot"],rotate(item["rotation"],x)) for x in item["shape"]["vertices"]]
        bounds=[(min(u),max(u)) for u in zip(*corners)]
        for part in item["parts"]:
            record=asset["parts"][part]
            for v in record["mesh"]["vertices"]:
                xyz=plus(record["physics"]["pivot"],v["position"])
                assert all(a-1e-6<=x<=z+1e-6 for (a,z),x in zip(bounds,xyz))
    # Adding an upper return leaves an empty quadrant. A hull would bridge
    # it. The library must refuse before creating any project record.
    missing=dict(db,regions=[*db["regions"],block("top",[0,1,0])],
              joins=[*db["joins"],dict(id="ledge",first="inner",second="top",
                    centre=[0,.5,0],normal=[0,1,0],area=.5)])
    concave,_=prepare(missing)
    try:
        binding(concave,shape_call=p.call,**opts)
    except Problem as error:
        assert error.diagnostic["code"]=="runtime.opening",error
        refusal=error.diagnostic
        assert abs(refusal["relativeExcess"]-1/6)<2e-6,refusal
    else:
        raise AssertionError("The fitting step filled the opening")
    assert p.call("session.attach")["revision"]==rev
    return opts,b,refusal
def open_panel(p):
    """Changing a hull from leaf to owner coordinates must preserve support."""
    from colliders import assembly
    from rounded import reframe
    from preparation import patterns
    cases=[]
    before=p.call("session.attach")["revision"]
    for seed in [0,1]:
        for pattern in list(patterns())[:3]:
            recipe=dict(id="panel",source=dict(kind="box",size=[2,1,.35]),
                        fracture=dict(pattern,seed=seed),material="glass")
            asset,_=prepare(recipe)
            keys=sorted(asset["parts"])
            cache={}
            fit=assembly(asset,keys,True,p.call,cache)
            assert abs(fit["fit"]["volume"]-.7)<.0000014
            assert len(fit["shape"]["parts"])==len(keys)
            assert digest(assembly(asset,keys,True,p.call,cache))==digest(fit)
            for child in fit["shape"]["parts"]:
                assert digest(reframe("leaf",child,child["vertices"]))==digest(child)
            cases.append(dict(recipe=recipe,vertices=fit["fit"]["vertices"],
                         fit=fit["fit"]["digest"],volume=fit["fit"]["volume"]))
    try:
        assembly({},[str(i) for i in range(17)],True,p.call,{})
    except Problem as exc:
        assert exc.diagnostic["code"]=="runtime.compoundParts"
    else:raise AssertionError("An owner exceeded the per-body shape limit")
    assert p.call("session.attach")["revision"]==before
    return cases


def exercise(folder):
    folder.mkdir(exist_ok=False,parents=True)
    doc=beam()
    with gb.sandbox() as p:
        opts,b,refusal=check_fit(p,doc)
        gb.write(folder/"rebased.json",open_panel(p))
    gb.write(folder/"recipe.json",doc)
    gb.write(folder/"options.json",opts)
    cli=[sys.executable,"-B",AUTHOR/"destruction.py","--library",folder/"library"]
    def run(*args):
        return json.loads(subprocess.check_output([*cli,*args]))
    plan=run("prepare",folder/"recipe.json")
    actual=run("bind","--plan",plan["id"],"--options",folder/"options.json")
    assert digest(b)==digest(actual)
    legacy=run("bind","--plan",plan["id"])
    assert all(a["body"]["shape"]["type"]=="box" for a in legacy["actors"].values())
    gb.write(folder/"fit.json",dict(id=plan["id"],binding=actual,rejected=refusal))
    print("Verified",len(b["actors"]),"colliders and refused",refusal["relativeExcess"],"excess")

if __name__=="__main__":
    exercise(Path(sys.argv[1]).resolve())
