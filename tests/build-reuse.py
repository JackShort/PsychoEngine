"""Rebuild a pinned scene in a private branch and compare sealed receipts."""
from pathlib import Path
import json,sys,time,uuid
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'scripts'))
from author import Client,record,root

def exercise(source,target,binary):
    target.mkdir(parents=True,exist_ok=False)
    original=json.loads((source/"author.json").read_text())
    project=Path(original["project"])
    c=Client(binary,source/"state" if (source/"state").is_dir() else None)
    key=str(uuid.uuid4())
    base=original["revision"]
    c.session=c("session.open",project=str(project),revision=base,requestKey=key+"/branch")["session"]
    rows=[]
    def build(rev):
        start=time.monotonic()
        job=c("build.create",revision=rev,requestKey=key+f"/queue{len(rows)}")
        status=c("job.wait",job=job["id"],timeoutMs=180000)
        elapsed=time.monotonic()-start
        assert status["state"]=="succeeded",status
        check=c("build.verify",build=status["build"])
        receipt=status["result"]
        row=dict(revision=rev,build=status["build"],verified=check["verified"],
             manifest=check["manifestSha256"],seconds=elapsed,reuse=receipt["reuse"])
        rows.append(row)
        record(target/"iterations.json",rows)
        return row
    try:
        first=build(base)
        repeat=build(base)
        assert first["manifest"]==repeat["manifest"]
        assert repeat["reuse"]["source"]==first["build"] and repeat["reuse"]["files"]>0
        revision=c("script.run",source="""
            return await call("scene.patch",{base:ctx.revision,requestKey:ctx.task+"/edit",
                ops:[{op:"game.set",field:"tickLimit",value:107}]})
        """,requestKey=key+"/variant")["result"]["revision"]
        assert base!=revision
        changed=build(revision)
        assert changed["manifest"]!=first["manifest"]
        assert changed["reuse"]["source"]==first["build"]
        assert changed["reuse"]["files"]>0
        restored=build(base)
        assert restored["manifest"]==first["manifest"]
        assert restored["reuse"]["source"]==changed["build"]
        assert not any(r["reuse"]["failedCopies"] for r in rows)
        print(json.dumps(rows,indent=2))
    finally:
        c("session.close",requestKey=key+"/close")

if __name__=="__main__":
    exercise(*(Path(v).resolve() for v in sys.argv[1:3]),
             Path(sys.argv[3]).resolve() if len(sys.argv)>3 else root/"target/release/engine")
