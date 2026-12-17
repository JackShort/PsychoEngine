"""Verify and export a project variant in a private branch of a sealed revision.

The edit is an ordinary scene.patch. No interventions or special simulation
paths are used to run the variant. A changed project has its own build ID.
"""
import argparse,json,sys,uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,record,root


def variant(source,destination,ops,binary):
    receipt=json.loads((source/"author.json").read_text())
    if destination.exists():
        raise FileExistsError(destination)
    if not isinstance(ops,list) or not ops:
        raise ValueError("Pass a nonempty JSON array of scene.patch operations")
    project=Path(receipt["project"])
    home=source/"state"
    c=Client(binary,home if home.is_dir() else None)
    c.session=receipt["session"]
    starting=c("session.attach")
    parent=receipt["revision"]
    key=str(uuid.uuid4())
    f=Client(binary,home if home.is_dir() else None)
    opened=f("session.open",project=str(project),revision=parent,requestKey=key+"/fork")
    assert opened["revision"]==parent and opened["branch"]!=starting["branch"]
    f.session=opened["session"]
    try:
        patch=f("script.run",source="""
            return await call("scene.patch",{base:ctx.revision,ops:ctx.input.ops,requestKey:ctx.task+"/patch"})
        """,input={"ops":ops},requestKey=key+"/edit")["result"]
        revision=patch["revision"]
        assert revision!=parent
        job=f("build.create",revision=revision,requestKey=key+"/build")
        result=f("job.wait",job=job["id"],timeoutMs=180000)
        if result["state"]!="succeeded":
            raise ValueError(str(result)[:1600])
        build=result["build"]
        assert build!=receipt["build"]
        verification=f("build.verify",build=build)
        relative="dist/"+build
        exported=f("export.web",build=build,path=relative,requestKey=key+"/export")
        assert exported["build"]==build
        manifest=json.loads((project/relative/"manifest.json").read_text())
        prior=json.loads((Path(receipt["export"])/"manifest.json").read_text())
        same={n:manifest["files"][n]["sha256"]==prior["files"][n]["sha256"]
              for n in manifest["files"] if n in prior["files"]}
        assert same["player_bg.wasm"]
        assert c("session.attach")["revision"]==starting["revision"]
        report=dict(revision=revision,parent=parent,build=build,verification=verification,
                    sourceBuild=receipt["build"],change=ops,sourceUnchanged=True,shared=same,
                    reuse=result["result"].get("reuse"),
                    export=str(project/relative),variant=True)
        destination.mkdir(parents=True)
        record(destination/"author.json",report)
        return {"build":build,"revision":revision,"retained":sum(same.values()),
                "changed":[name for name in same if not same[name]]}
    finally:
        f("session.close",requestKey=key+"/close")


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("source",type=Path)
    p.add_argument("out",type=Path)
    p.add_argument("ops",type=json.loads)
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    a=p.parse_args()
    print(json.dumps(variant(a.source.resolve(),a.out.resolve(),a.ops,a.engine.resolve())))
