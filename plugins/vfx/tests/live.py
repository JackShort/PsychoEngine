"""Read-only registered extension queries at the exact sampled presentation."""
from authoring import refusal
from project import *

def qualify(p):
    c=p.client
    meta=json.loads((p.out/"author.json").read_bytes())
    build=meta["build"]
    source=(PLUGIN/"examples/probe-live.psy").read_text()
    eff=[dict(id="source",document="falls")]
    initial=p.cook("inspect",dict(particles=1),eff)["report"]["query"]
    reject=[dict(plugin="vfx",method="pause",args=dict(handle=17))]
    run=c("run.start",build=build,seat=0,requestKey=key())["run"]
    try:
        t=c("run.step",run=run,ticks=181,expectedTick=0,requestKey=key())["tick"]
        state=c("play.inspect",run=run,extensionQueries=initial["extensionQueries"])
        write(p.out/"native-extension.json",state["extensionQueries"])
        assert state["extensionQueries"]["tick"]==t==181
        assert state["extensionQueries"]["rows"][2]["value"]["live"]==288
        refusal(lambda:c("play.inspect",run=run,extensionQueries=reject),"is a command")
        assert state["digest"]==c("play.inspect",run=run)["digest"]
    finally:
        c("run.stop",run=run,expectedTick=t,requestKey=key())

    def act(op,**args):return c("runtime."+op,requestKey=key(),**args)
    instance=act("open",build=build,controls=True,width=960,height=540)["instance"]
    try:
        def attach():return act("attach",instance=instance)["attachment"]
        reader=attach()
        control=act("attach",instance=instance,access="control")["attachment"]
        def send(verb,code,ms):
            act("input",attachment=control,actions=[dict(type=verb,key=code),dict(type="wait",ms=ms)])
        send("press","Enter",700)
        def basic():return c("runtime.query",attachment=reader,parts=["gameplay"])
        state=basic()
        handle=state["gameplay"]["state"]["handle"]
        rows=[]
        def inspect(target,capture=True):
            args=dict(document="falls",handle=handle,attachment=reader,parameters=["flow"],
                      requestedTick=basic()["stamp"]["tick"],capture=capture)
            res=c("script.run",source=source,input=args,requestKey=key())["result"]
            rows.append(res)
            write(p.out/"live.json",dict(build=build,instance=instance,rows=rows))
            r=res["profile"]
            cpu=r["observed"]
            gpu=r["counters"]["total"]
            assert r["instance"]==instance and r["build"]==build and res["handle"]==handle
            assert r["tick"]==cpu["emitters"]["drops"]["tick"]==gpu["tick"]==res["stamp"]["tick"]
            assert r["frame"]==res["stamp"]["gpuFrame"]==gpu["frame"]
            assert gpu["live"]==sum(x["live"] for x in cpu["emitters"].values())
            assert cpu["parameters"]["flow"]["value"]["value"][0]==target==res["flow"]
            assert len(cpu["particles"])==4 and len(r["graph"]["passes"])>=10
            assert not capture or res["artifact"]
            assert len(rows)<2 or rows[-2]["frame"]<res["frame"]
            print("Frame",r["frame"],"tick",r["tick"],"flow",target,"particles",gpu["live"],flush=True)
        inspect(2)
        refusal(lambda:c("runtime.query",attachment=reader,extensionQueries=reject),"is a command")
        send("down","KeyL",900)
        inspect(.5)
        act("detach",attachment=reader)
        send("up","KeyL",900)
        reader=attach()
        inspect(2)
        print("Reattached to",instance,"after input, no reset")
    finally:
        act("close",instance=instance)
if __name__=="__main__":
    qualify(Project(sys.argv[1],sys.argv[2]))
