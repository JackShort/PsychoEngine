"""Cross-check installed Psychoscript against an independently decoded source.

No external models. Exercise both a nonuniformly scaled node and an
unequal-weight skinned rest pose, both with split normal and UV seams.
"""
import copy
import json
import math
from pathlib import Path
import runpy
import sys

HERE=Path(__file__).resolve().parent
support=runpy.run_path(str(HERE/"solid-proof.py"))
ROOT=support["ROOT"]
publish=support["publish"]
gb=support["gb"]
NAME=support["NAME"]
sys.path.insert(0,str(ROOT/"tests"))
from imported import model as original_model, compare
from source import cooked_source

def call_fitted(p,tag,**options):
    script=(HERE/"fitted.psy").read_text()+"\nreturn await fittedSolid(ctx.input)"
    return p.call("script.run",source=script,input=options,requestKey=tag)["result"]

def require_refusal(p,records,name,why,fn):
    rev=p.call("session.attach")["revision"]
    try:
        fn()
    except RuntimeError as error:
        if why not in str(error):
            raise
    else:
        raise AssertionError("unexpected approval "+name)
    assert rev==p.call("session.attach")["revision"]
    records[name]=why

def execute(folder,rigged,grant):
    folder.mkdir()
    p=gb.Project(folder,"fitted")
    base=support["assemble"].install(p,[NAME])
    lock=support["release"](p,NAME)
    file=p.root/"assets"/"tile.gltf"
    gb.write(file,original_model(rigged))
    rev=p.call("asset.import",base=base,id="tile",path="assets/tile.gltf",
          author="Studio Example",license="Original generated geometry",distribute=grant,
          settings=dict(visual=True,mergeStatic=False,clustered=False),requestKey="tile")["revision"]
    src=cooked_source(p.call,"tile",piece=None,revision=rev,rights={"distribute":grant})
    normal_error=compare(src)
    options=dict(id="tile",distribute=grant)
    result=call_fitted(p,"pages",pageSize=3,**options)
    single=call_fitted(p,"single",pieces=[0],**options)
    assert result["reads"]>single["reads"]
    for key in ("mesh","sourceAsset","slots","warnings"):
        assert result[key]==single[key],key
    provenance=result["sourceAsset"]
    mesh=result["mesh"]
    assert provenance["pieces"]==[0] and provenance["distribute"]==grant
    assert mesh["indices"]==[i for tri in src["triangles"] for i in tri]
    assert mesh["materials"]==["outside"]*12
    deviations={}
    for key in ("positions","uv","normals"):
        assert len(mesh[key])==len(src[key])==24
        deviations[key]=max(math.dist(a,b) for a,b in zip(mesh[key],src[key]))
        assert deviations[key]<2e-7,(key,deviations)
    centre=[sum(col)/len(col) for col in zip(*mesh["positions"])]
    pattern=dict(type="planes",planes=[dict(point=centre,normal=[1,.07,.33])])
    doc=dict(version=1,id="panel",mesh=mesh,sourceAsset=provenance,pattern=pattern,material="ceramic",
             rest=[0,1.45,0],anchors=["part00"])
    query={"source":doc}
    gb.write(folder/"input.json",query)
    dry=publish(p,lock,"review",args=query)
    assert dry["revision"]==rev and dry["report"]["parts"]==2
    assert dry["report"]["shape"]["relativeError"]<1e-7
    assert dry["proposal"]["rights"]["asset"]==provenance
    assert len(dry["models"])==4
    rejects={}
    def reject(name,why,fn):
        require_refusal(p,rejects,name,why,fn)
    def change(prop,bad):
        item=copy.deepcopy(query)
        item["source"]["sourceAsset"][prop]=bad
        return lambda:publish(p,lock,"changed-"+prop,args=item)
    if not grant:
        reject("sourceGrant","Source model has no distribution grant",
              lambda:call_fitted(p,"escalate",id="tile",distribute=True))
        reject("derivedGrant","Source model has no distribution grant",change("distribute",True))
    reject("duplicateSelection","unique pieces",lambda:call_fitted(p,"duplicates",id="tile",pieces=[0,0]))
    for prop,bad in (("author","Other"),("license","Overridden credit"),("digest","f"*64),
                     ("meshId","d"*64),("pin","a"*64)):
        reject(prop,"Preserve the registered model identity",change(prop,bad))
    for field in ("positions","normals","uv"):
        item=copy.deepcopy(query)
        rows=item["source"]["mesh"][field]
        if field=="positions":
            for row in rows:
                row[0]+=.013
        else:
            rows[0][1]+=.004
        reject(field,"Cooked shape differs",lambda:publish(p,lock,"changed-"+field,args=item))
    for field,err in (("base","current revision"),("binding","changed geometry"),
                      ("surfaces","changed geometry"),("rights","source rights"),
                      ("models","Unapproved cooked model")):
        proposal=copy.deepcopy(dry["proposal"])
        proposal[field]={} if field in ("models","rights") else "0"*64
        reject(field,err,lambda:publish(p,lock,"mixed-"+field,args=query,commit=proposal))
    reject("release","Review the installed",lambda:publish(p,"0"*64,"mixed-lock",args=query))
    raw=copy.deepcopy(doc)
    del raw["sourceAsset"]
    private=publish(p,lock,"raw",args={"source":raw})
    assert all(not m["distribute"] for m in private["models"].values())
    assert not set(private["models"]) & set(dry["models"])
    assert rev==p.call("session.attach")["revision"]
    accepted=publish(p,lock,"accept",args=query,commit=dry["proposal"])
    assert accepted["proposal"]==dry["proposal"]
    assert accepted["revision"]!=rev
    reject("stale","current revision",lambda:publish(p,lock,"stale",args=query,commit=dry["proposal"]))
    again=publish(p,lock,"verified",args=query)
    assert all(m["reuse"] for m in again["models"].values())
    for key,reviewed in again["models"].items():
        meta=p.call("asset.inspect",id=key,verify=True)["asset"]
        assert not reviewed["digest"]==provenance["digest"] and reviewed["digest"]==meta["digest"]
        assert meta["distribute"]==grant
        assert provenance["digest"] in json.dumps(reviewed["inputs"]),reviewed["inputs"]
        assert "Studio Example" in meta["author"]
        assert provenance["license"] in meta["license"]
    page=publish(p,lock,"short-page",args=query,limit=2)
    assert not page["ready"] and not page["binding"]
    receipt=page["continuation"]
    assert receipt["next"]==2 and len(receipt["registered"])==2
    def resume(code,copy):
        return publish(p,lock,code,args=query,continuation=copy,limit=2)
    last=resume("resume-page",receipt)
    assert last["ready"] and last["binding"] and not last["continuation"]
    assert {**page["models"],**last["models"]}==again["models"]
    bad=dict(receipt,base=rev)
    reject("oldPage","verified surface page",lambda:resume("receipt-revision",bad))
    bad=dict(receipt,next=3)
    reject("missingPage","verified surface page",lambda:resume("receipt-short",bad))
    bad=dict(receipt,identity=dict(receipt["identity"],surfaces="f"*64))
    reject("mixedPage","verified surface page",lambda:resume("receipt-mixed",bad))
    key=next(iter(receipt["registered"]))
    bad=copy.deepcopy(receipt)
    bad["registered"][key]="0"*64
    reject("swappedPage","Earlier surface changed",lambda:resume("receipt-digest",bad))
    reject("excessPage","Decrease the surface page",lambda:publish(p,lock,"oversize",args=query,limit=90))
    bad=copy.deepcopy(again["proposal"])
    bad["models"]["unreviewed"]="f"*64
    reject("extraEntry","complete proposal",lambda:publish(p,lock,"unexpected-extra",args=query,commit=bad))
    # Same model bytes and display credit, but the original input link is
    # absent. A digest-only cache would silently erase source provenance.
    cooked=support["cook"](p,NAME,lock,"compileSolid",query,"raw-again")
    request=support["artifact"](p,cooked,"surfaces")["models"][key]["request"]
    cut=p.call("scene.patch",base=accepted["revision"],ops=[dict(op="asset.remove",id=key)],
               requestKey="unregister")["revision"]
    remade=p.call("models.prepare",base=cut,id=key,requestKey="recreate",
               **dict(request,author=provenance["author"],license=provenance["license"],distribute=grant))
    assert remade["details"]["digest"]==receipt["registered"][key]
    assert not any(v.get("id")=="tile" for v in remade["details"]["inputs"])
    reject("noParent","Model content changed",lambda:publish(p,lock,"flat",args=query))
    forged=dict(receipt,base=remade["revision"])
    reject("priorParent","Earlier surface provenance changed",lambda:resume("erased-parent",forged))
    info=dict(release=lock,rigged=rigged,distribute=grant,source=provenance,meshPages=result["reads"],
       positions=len(mesh["positions"]),normalsError=normal_error,errors=deviations,refusals=rejects,
       derived=again["models"],revision=accepted["revision"],relativeError=dry["report"]["shape"]["relativeError"])
    gb.write(folder/"checks.json",info)
    print("rigged",rigged,"grant",grant,"diffs",deviations,"negative cases",len(rejects),flush=True)
    return info

if __name__=="__main__":
    dest=Path(sys.argv[1]).resolve()
    dest.mkdir(exist_ok=False)
    rows=[]
    for mode in [False,True]:
        rows.append(execute(dest/("skin" if mode else "rigid"),mode,mode))
        gb.write(dest/"checks.json",rows)
