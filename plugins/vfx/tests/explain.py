"""Real committed rows, no browser or synthetic GPU samples."""
import sys
from project import Project,key,write
from authoring import refusal
import falls


def qualify(p):
    scene=falls.scene(p,64)
    c=p.client
    source=[dict(id="source",document="falls")]
    run=c("run.start",revision=p.rev,seat=0,requestKey=key())["run"]
    tick=0
    try:
        tick=c("run.step",run=run,ticks=241,expectedTick=0,requestKey=key())["tick"]
        snap=c("play.inspect",run=run)
        args=dict(handle=snap["state"]["handle"],parameters=["flow"],particles=1)
        query=p.cook("inspect",args,source)["report"]["query"]
        rows=c("play.inspect",run=run,extensionQueries=query["extensionQueries"])["extensionQueries"]
        # Use a tile envelope with no GPU fields to test unavailable metrics.
        obs=dict(tick=tick,frame=1,extensionQueries=rows)
        def explain(**fields):
            return p.cook("explain",dict(observation=obs,requestedTick=tick-1,**fields),source)["report"]
        r=explain()
        e=r["explanation"]
        assert r["digest"]==scene["effect"] and "measurement" not in r
        assert e["available"]["guest"] and not e["available"]["gpuCounters"]
        assert e["tick"]==tick and not e["exact"]
        f=next(x for x in e["findings"] if x["path"]=="emitters/spray/capacity")
        assert f["scope"]=="cumulative" and f["rule"]=="capacity.exhausted"
        losses=r["diagnostics"]["observed"]["emitters"]["spray"]["dropped"]
        assert f["evidence"]["value"]==losses==1200
        assert not any(x["scope"]=="frame" for x in e["findings"])
        write(p.out/"observed.json",dict(query=rows,explanation=e,diagnostics=r["diagnostics"]))
        refusal(lambda:explain(expectedInputDigest="wrong"),"expectedInputDigest")
        refusal(lambda:explain(seconds=1),"reference settings")
        rows["rows"][0]["value"]["tick"]-=1
        refusal(explain,"expected committed guest queries")
        assert snap["digest"]==c("play.inspect",run=run)["digest"]
        print("Real committed rows at",tick,"explained",losses,"cumulative capacity losses")
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())


if __name__=="__main__":
    qualify(Project(*sys.argv[1:]))
