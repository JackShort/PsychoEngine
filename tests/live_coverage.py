"""Observe an actual presented game. Reuse coverage.py's analytic test shader."""
import argparse
import json
from pathlib import Path
from coverage import author, artifact
from gpu_fixture import Client, root, key, digest

def check(c,game,folder,profile):
    instance=c("runtime.open",profile=profile,build=game["build"],controls=True,width=1280,height=720,requestKey=key())["instance"]
    rows=[]
    def attach():
        return c("runtime.attach",instance=instance,requestKey=key())["attachment"]
    try:
        link=attach()
        opts=dict(attachment=link,parts=["memory","renderer"])
        control=c("runtime.attach",instance=instance,access="control",requestKey=key())["attachment"]
        c("runtime.input",attachment=control,requestKey=key(),actions=[
            dict(type="press",key="Enter"),dict(type="wait",ms=385)])
        c("runtime.detach",attachment=control,requestKey=key())
        base=c("runtime.query",**opts)
        assert not base["renderer"]["extensions"].get("coverage")
        rejected=[]
        for selector in [{"plugin":"resonance","pass":"absent"},{"plugin":"resonance","pass":"layers","more":1},
                         {"plugin":"unknown","pass":"layers"},{"plugin":"resonance","pass":"bad id"}]:
            try:
                c("runtime.query",**opts,measureDraw=selector)
            except RuntimeError as e:
                assert "measureDraw" in str(e),e
                rejected.append(selector)
            else:
                raise AssertionError("invalid draw accepted")
        for i,mode in enumerate(["layers","empty","edge","saturated","layers"]):
            capture=mode=="layers"
            args=dict(**opts,measureDraw={"plugin":"resonance","pass":mode},hdrPoints=[[.5,.5]])
            if capture:
                args["requestKey"]=key()
                sample=c("runtime.capture",**args)
                assert c("runtime.capture",**args)==sample
            elif mode=="edge":
                sample=c("script.run",source='return await call("runtime.query",ctx.input)',input=args,requestKey=key())["result"]
            else:
                sample=c("runtime.query",**args)
            (folder/f"{profile}-frame-{i}.json").write_text(json.dumps(sample,indent=2))
            assert sample["instance"]==instance and sample["build"]==game["build"]
            stamp=sample["stamp"]
            m=sample["coverage"]
            assert not m.get("unavailable"),m
            assert m["frame"]==stamp["gpuFrame"]==sample["renderer"]["frame"]==sample["hdr"]["gpuFrame"]
            assert m["tick"]==stamp["tick"]>0
            assert sample["presentation"]["stamp"]["frame"]==stamp["frame"]
            assert m["size"]==sample["renderer"]["internal"][:2]
            assert m["plugin"]=="resonance" and m["pass"]==mode
            assert m["frame"]>base["stamp"]["gpuFrame"]
            w,h=m["size"]
            a,b=m["depthPassed"],m["positiveWeight"]
            assert sum(a["bins"])==sum(b["bins"])==w*h
            assert a["lowerBound"]==b["lowerBound"]==(mode=="saturated")
            if capture:
                # The shader uses strict comparisons against pixel centres.
                half=w//2
                left=(3*w+1)//4
                assert a["fragments"]==2*(half+left)*h and b["fragments"]==(2*half+left)*h,(w,h,a,b)
                assert a["pixels"]==b["pixels"]==left*h and b["overlap"]==half*h
                assert a["peak"]==4 and b["peak"]==3
                out=artifact(c,m)
                assert out[:8]==b"\x89PNG\r\n\x1a\n" and m["image"]!=sample["artifact"]["id"]
                (folder/f"{profile}-{i}-coverage.png").write_bytes(out)
                ref=sample["artifact"]
                meta=c("artifact.read",id=m["image"],bytes=1)["metadata"]
                assert meta["output"]==ref["id"] and meta["presentation"]["gpuFrame"]==m["frame"]
                color=artifact(c,{"image":ref["id"],"sha256":meta["color"]})
                (folder/f"{profile}-{i}-color.png").write_bytes(color)
            elif mode=="edge":
                assert a==b and a["pixels"]==(w-(3*w+1)//4)*h
            elif mode=="empty":
                assert a==b and a["pixels"]==0 and a["mean"] is None and a["bounds"] is None
            else:
                assert a==b and a["saturated"]==1 and a["peak"]==2048
            clear=c("runtime.query",**opts)
            assert not clear["renderer"]["extensions"].get("coverage")
            assert clear["stamp"]["gpuFrame"]>m["frame"]
            assert not clear.get("coverage")
            rows.append(dict(stamp=stamp,coverage=m,presentation=sample["presentation"]))
            if i==2:
                c("runtime.detach",attachment=link,requestKey=key())
                link=opts["attachment"]=attach()
        assert rows[-1]["stamp"]["frame"]>rows[0]["stamp"]["frame"]
        assert rows[-1]["stamp"]["tick"]>rows[0]["stamp"]["tick"]
        print(profile,"live draw checks passed",instance,rows[-1]["stamp"]["frame"],flush=True)
        return dict(profile=profile,rows=rows,rejected=rejected)
    finally:
        c("runtime.close",instance=instance,requestKey=key())

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--reuse",action="store_true")
    parser.add_argument("--prepare",action="store_true")
    parser.add_argument("--results",type=Path)
    args=parser.parse_args()
    out=args.output.resolve()
    out.mkdir(parents=True,exist_ok=args.reuse)
    engine=args.engine.resolve()
    if not args.reuse:author(out,engine)
    if args.prepare:return
    auth=json.loads((out/"author.json").read_bytes())
    c=Client(engine,out/"state")
    c.session=auth["session"]
    if args.results:
        out=args.results.resolve()
        out.mkdir(parents=True)
    rows=[check(c,auth,out,profile) for profile in ("standard","compact")]
    assert c("session.attach")["revision"]==auth["revision"]
    (out/"live-proof.json").write_text(json.dumps(dict(engine=digest(engine),build=auth["build"],checks=rows),indent=2)+"\n")

if __name__=="__main__":main()
