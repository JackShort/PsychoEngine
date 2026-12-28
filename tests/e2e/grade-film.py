"""Verify keyframed display controls on the resolved film, with linear beauty preserved.

Authors tests/fixtures/grading.venom first, unless the folder already holds it.
"""
import argparse,json,subprocess,sys,tempfile,uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"scripts"))
from author import Client,root,record

def test(folder,engine,backend=None):
    if not (folder/"author.json").is_file():
        subprocess.run([sys.executable,"-B",root/"scripts/author.py",root/"tests/fixtures/grading.venom",
                        "--out",folder,"--engine",engine],check=True,cwd=root)
    receipt=json.loads((folder/"author.json").read_text())
    c=Client(engine,folder/"state")
    c.session=receipt["session"]
    def submit(cmd,**data): return c(cmd,requestKey=str(uuid.uuid4()),**data)
    def shoot(changes):
        shot=dict(id="test",camera="camera",range=[0,3],**changes)
        take=dict(build=receipt["build"],take="focus",
            sequence=dict(version=1,title="Curve study",sensorMm=36,aspect=[16,9],fps=[24,1],shots=[shot]))
        sample=c("sequence.sample",**take,frames=[0,1,2])
        views=[r["views"][0]["camera"]for r in sample["rows"]]
        job=submit("film.plan",**take,width=320,height=180,temporal=1,spatial=1,preset="review",warmup=2,
                   outputs=["png","exr"],passes=[])
        plan=job["id"]
        options = {"backend": backend} if backend else {}
        result=c("job.wait",job=submit("film.render",plan=plan,**options)["id"],timeoutMs=180000)
        assert result["state"]=="succeeded",str(result)[:1300]
        if backend:
            report = result["result"]
            assert report["backend"] == backend, report
            assert report["profile"]["readbackBytes"] > 0, report
            if backend == "browser":
                assert report["profile"]["browserBatches"] > 0, report
                assert report["profile"]["peakWasmBytes"] > 0, report
                assert report["profile"]["peakGpuBytesEstimate"] > 0, report
        assert c("film.verify",plan=plan)["valid"]
        sheet=c("film.inspect",plan=plan,frames=[0,1,2],tileWidth=240)
        assert sheet["channels"]==["png","beauty"]
        return dict(plan=plan,views=views,rows=sheet["rows"],path=sheet["path"],state=sample["stateHash"])
    base=shoot({})
    changed=shoot(dict(grade=dict(curve="linear",bloom=0,grain=0,vignette=0,sharpen=0),
        tracks={"grade.stops":{"keys":[{"frame":0,"value":-1},{"frame":2,"value":1}]},
                "grade.whiteBalance":[1,.5,.3]}))
    compare=c("film.compare",left=base["plan"],right=changed["plan"],frames=[0,1,2],decode=True)
    record(folder/"film.json",dict(base=base,changed=changed,compare=compare))
    assert compare["sameTake"] and len(compare["rows"])==3
    assert all(row["channels"]["beauty"]["equalPixels"] and not row["channels"]["png"]["equalPixels"]
               for row in compare["rows"])
    assert base["state"]==changed["state"]
    assert all(v["grade"]["curve"]=="neutral" for v in base["views"])
    assert [c["grade"]["stops"] for c in changed["views"]]==[-1,0,1]
    for a,b in zip(base["rows"],changed["rows"]):
        left,right=a["channels"],b["channels"]
        assert left["png"]["sha256"]!=right["png"]["sha256"]
        assert left["beauty"]["channels"]==right["beauty"]["channels"]
    print("Three display frames changed. Linear channels matched.",base["plan"],changed["plan"])
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path,nargs="?",help="defaults to a temporary folder")
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--backend", choices=("native", "browser"), help="Require the selected GPU film worker")
    args=parser.parse_args()
    if args.folder:
        test(args.folder.resolve(),args.engine.resolve(),args.backend)
    else:
        with tempfile.TemporaryDirectory(prefix="grade-film-") as folder:
            test(Path(folder).resolve(),args.engine.resolve(),args.backend)
