"""Round-trip site edits via an installed Vegetation guest and the public planner's receipts."""
import argparse
import json
import os
from pathlib import Path
from habitat import ROOT,guestbuild,save

def check(folder):
    read=lambda f: json.loads((folder/f).read_text())
    name="vegetation"
    manifest=json.loads((ROOT/"plugin.json").read_text())
    output=dict(sdk=os.environ.get("PIN"),version=manifest["version"],cost=[],plans=[])
    with guestbuild.sandbox() as p:
        release=p.call("plugin.package.inspect",path=str(ROOT),id=name)["release"]
        pin=output["sha256"]=release["sha256"]
        rev=p.call("plugin.package.install",path=str(ROOT),id=name,sha256=pin,
            base=p.base,allow={name:manifest["permissions"]},requestKey="install")["revision"]
        doc="valley"
        expected=None
        def call(method,args,*,source=True,reject=None):
            files=[dict(id="source",document=doc)] if source else []
            result=p.call("plugin.cook",id=name,method=method,sha256=pin,args=args,files=files,
                     requestKey="trial-"+method+str(len(output["cost"])),reject=reject)
            if reject:
                output["cost"].append(dict(method=method,refused=result["message"][:270]))
                return result
            assert result["sha256"]==pin
            output["cost"].append(dict(method=method,**result["cost"]))
            return result
        for tag in ["initial","overrides","reroute"]:
            plan=read(tag+".json")
            cfg=plan["configuration"]
            made=call("create",dict(preset=cfg["biome"],patch=cfg),source=False) if tag=="initial" else call("edit",
               dict(patch={k:cfg[k] for k in (["overrides"] if tag=="overrides" else ["roads"])}))
            req=dict(base=rev,id=name,document=doc,invocation=made["invocation"]["id"],source=made["files"]["source"]["id"])
            if expected:req["expected"]=expected
            assert p.call("plugin.apply",**req,dryRun=True)["changes"]
            assert p.call("session.attach")["revision"]==rev
            rev=p.call("plugin.apply",**req,requestKey="store-"+tag)["revision"]
            payload=p.call("plugin.documents",id=name,document=doc)["rows"][0]
            assert payload["value"]==cfg
            expected=payload["digest"]
            validated=call("validate",{})["report"]
            compiled=call("compile",{})
            report=compiled["report"]
            assert validated==report==made["report"]
            assert report["candidates"]==len(plan["rows"])
            assert report["propagated"]==sum(bool(c[2]) for c in plan["cache"])
            assert report["overrideEdits"]==len(cfg.get("overrides",{}))
            assert report["unmatchedCount"]==0
            scatter=p.call("artifact.read",id=compiled["files"]["scatter"]["id"])["data"]
            ids={r[0] for r in plan["rows"] if not r[0].endswith("s")}
            for batch in scatter["batches"]:
                found=p.call("geometry.scatter",revision=rev,**batch["args"])["rows"]
                assert len(found)==len(batch["records"])
                for item,row in zip(batch["records"],found):
                    assert len(row["placements"])*item["cluster"]>=item["wanted"]
                    for i in range(item["wanted"]):ids.remove(item["key"]+"/"+str(i))
            assert not ids
            output["plans"].append(dict(tag=tag,report=report,document=expected))
        oid=next(iter(cfg["overrides"]))
        cleared=call("edit",dict(patch=dict(overrides={oid:None})))["report"]
        assert cleared["overrideEdits"]==2
        unknown=cfg["id"]+"/9.9/0/canopy/1"
        dangling=call("edit",dict(patch=dict(overrides={unknown:dict(remove=True)})))["report"]
        assert dangling["unmatched"]==[unknown]
        for patch,error in [(dict(propagation=dict(steps=4)),"propagation.steps"),
                            (dict(masks=[dict(kind="soil",bounds=[0,0,5,5],grid=[[.2],[.3,.4]])]),"masks[0]"),
                            (dict(exclusions=[dict(center=[1,1],radiusM=-1)]),"radiusM"),
                            (dict(overrides={oid:dict(remove=True,protect=True)}),"overrides."),
                            (dict(candidateLimit=len(plan["rows"])-1),"candidates")]:
            call("edit",dict(patch=patch),reject="vegetation."+error if error!="radiusM" else error)
        assert p.call("session.attach")["revision"]==rev
        output.update(unchanged=rev,unmatched=dangling["unmatched"],cleared=oid)
        save(folder/"installed-sites.json",output)
        print("Verified",len(output["plans"]),"plans,",len(output["cost"]),"installed invocations,",pin)

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("folder",type=Path,help="Completed tests/placement.py output")
    check(ap.parse_args().folder.resolve())
