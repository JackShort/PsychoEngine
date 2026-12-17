"""Check authored sky lighting over CLI, MCP and Psychoscript and compare GPU trials."""
import argparse,json,statistics,sys,uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root,record
from collection import read
from toolsets import Bridge

def test(folder,engine,tag):
    receipt=read(folder/"author.json")
    c=Client(engine,folder/"state" if (folder/"state").is_dir() else None)
    c.session=receipt["session"]
    ids=dict(revision=receipt["revision"],directions=[[1,0,0],[0,1,0],[0,0,-1]],roughness=0.25)
    response=c("sky.inspect",**ids)
    assert response["mode"]=="ggx" and len(response["rows"])==3
    expected=read(Path(receipt["export"])/"manifest.json")["files"]["world.sky"]
    assert expected["sha256"]==response["packageSha256"] and expected["bytes"]==response["bytes"]
    with_mcp=Bridge(c,c.session)
    try:
        mcp=with_mcp.use("sky.inspect",c.session,**ids)
        assert mcp==response
    finally:
        with_mcp.close()
    ps=c("script.run",input=ids,source='return await call("sky.inspect",ctx.input)',requestKey=str(uuid.uuid4()))["result"]
    assert ps==response
    for bad in [dict(directions=[[0,0,0]]),dict(roughness=-0.1)]:
        try:
            c("sky.inspect",**bad)
            raise AssertionError("Invalid sky request accepted")
        except RuntimeError:
            pass
    modes={}
    for profile in ["standard","compact"]:
        source=folder.with_name(folder.name+"-"+tag+"-"+profile)
        report=read(source/"report.json")
        assert report["sha256"]==expected["sha256"] and report["build"]==receipt["build"]
        assert report["profile"]==profile
        samples={}
        for name in ["box","ggx"]:
            group=[row for row in report["rows"] if row["mode"]==name]
            assert len(group)==2 and all(row["digest"]==report["scene"]["digest"] for row in group)
            timings=[r for row in group for r in row["timings"]]
            if report["scene"]["gpu"]["timestampsAvailable"]:
                assert len(timings)>=0.95*report["frames"]*len(group)
            samples[name]=dict(bytes=group[0]["bytes"],specular=group[0]["specular"],
               gpuSamples=len(timings),forwardMs=statistics.median(r[2] for r in timings) if timings else None,
               gpuMs=statistics.median(r[1] for r in timings) if timings else None)
        assert samples["box"]["bytes"]==samples["ggx"]["bytes"]
        assert samples["ggx"]["specular"]["changed"]>100
        modes[profile]=dict(scene=report["scene"],comparison=samples,controlBytes=report["control"],
              filteredBytes=report["ggx"],invalid=report["invalid"]["failure"])
    return dict(build=receipt["build"],api=response,cliMcpScript=True,profiles=modes)

if __name__=="__main__":
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    flags.add_argument("--out",type=Path,required=True)
    flags.add_argument("--tag",default="sky")
    flags.add_argument("reports",type=Path,nargs="+")
    args=flags.parse_args()
    report={folder.name:test(folder,args.engine.resolve(),args.tag) for folder in args.reports}
    args.out.parent.mkdir(parents=True,exist_ok=True)
    record(args.out,report)
    for name,game in report.items():
        for profile,samples in game["profiles"].items():
            ref,ggx=[samples["comparison"][style]for style in ["box","ggx"]]
            print(name,profile,ggx["specular"]["changed"],"pixels. Median forward time",ref["forwardMs"],ggx["forwardMs"])
