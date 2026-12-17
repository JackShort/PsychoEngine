"""Exercise the installed publisher at the fragment limit. Run in a fresh project."""
from pathlib import Path
import os,runpy,sys
HERE=Path(__file__).resolve().parent
spec=runpy.run_path(str(HERE/"solid-stress.py"))
support=spec["tools"]
NAME=support["NAME"]
gb=support["gb"]

def batch(folder,background):
    folder.mkdir()
    p=gb.Project(folder,"layers")
    base=support["assemble"].install(p,[NAME])
    lock=support["release"](p,NAME)
    pattern=list(spec["specifications"]())[-1][1]
    ops=[dict(op="replace",path="/pattern",value=pattern)]
    args={"ops":ops}
    query={"args":args,"release":lock}
    results={}
    def send(stamp,approve=None,continuation=None):
        source=(HERE/"fitted.psy").read_text()+"\n"+(HERE/"publish.psy").read_text()
        source+="\nreturn await publishSolid(ctx.input)"
        request=dict(source=source,input=dict(query,commit=approve,continuation=continuation),
                     requestKey=stamp)
        if background:
            task=p.call("script.submit",**request)
            while True:
                done=p.call("job.wait",job=task["id"],timeoutMs=180000)
                if done["state"] not in {"queued","pending","running"}:
                    break
            if done["state"]!="succeeded":
                raise RuntimeError(str(done)[:1800])
            response=done["result"]
        else:
            response=p.call("script.run",**request)
        row=response["result"]
        start,end,total=(row["proposal"][k] for k in ("first","end","total"))
        assert 0<=start<end<=total==64 and end-start==len(row["models"])
        count=sum(int(v["reuse"]) for v in row["models"].values())
        info=dict(first=start,end=end,models=len(row["models"]),reuse=count,
                  usage=response.get("usage"),revision=row["revision"],ready=row["ready"])
        print(stamp,info,flush=True)
        results[stamp]=info
        gb.write(folder/"checks.json",results)
        return row
    page=0
    carry=None
    verified={}
    current=base
    while True:
        page+=1
        first=send("prepare"+str(page),continuation=carry)
        assert first["revision"]==current==p.call("session.attach")["revision"]
        assert not first["binding"] and not first["continuation"] and not first["ready"]
        applied=send("write"+str(page),first["proposal"],carry)
        assert applied["revision"]!=current
        assert applied["proposal"]==first["proposal"]
        verified.update(applied["proposal"]["models"])
        current=applied["revision"]
        if applied["ready"]:break
        carry=applied["continuation"]
        assert carry and not applied["binding"] and 0<carry["next"]<64
    assert len(verified)==64 and applied["binding"] and not applied["continuation"]
    assert page==2 and results["write1"]["end"]==40
    prior=None
    found={}
    for i in range(1,page+1):
        last=send("cached"+str(i),continuation=prior)
        assert last["revision"]==current
        assert all(item["reuse"] for item in last["models"].values())
        found.update(last["proposal"]["models"])
        prior=last["continuation"]
    assert last["ready"] and last["binding"] and not prior
    assert found==verified and p.call("session.attach")["revision"]==current

if __name__=="__main__":
    batch(Path(sys.argv[1]).resolve(),"--background" in sys.argv)
