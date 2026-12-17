"""Measure real key events, committed animation and WebGPU coverage in a single instance."""
import argparse,base64,json,sys,subprocess,uuid,time,gzip
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import root,Client

def test(binary,folder,existing):
    if not existing:
        subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/motion.psy","--engine",binary,
                        "--out",folder,"--browser"],cwd=root,check=True,timeout=300)
    meta=json.loads((folder/"author.json").read_text())
    c=Client(binary,folder/"state")
    c.session=meta["session"]
    def run(op,**args):
        return c("runtime."+op,requestKey=str(uuid.uuid4()),**args)
    opened=run("open",build=meta["build"],controls=True,width=820,height=512)
    instance=opened["instance"]
    try:
        observer=run("attach",instance=instance)["attachment"]
        driver=run("attach",instance=instance,access="control")["attachment"]
        watch=run("subscribe",attachment=observer,entities=["actor"],motion=True,coverage=True,profile=True)
        run("input",attachment=driver,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=250),
             dict(type="down",key="d"),dict(type="wait",ms=635),dict(type="up",key="d"),dict(type="wait",ms=515)])
        data=c("runtime.feel",attachment=observer,entity="actor",axis="moveX",keyCode="KeyD",
               after=watch["status"]["frame"],raw=True,limit=128)
        (folder/"feel.json").write_text(json.dumps(data,indent=2))
        game=run("capture",attachment=observer,parts=["camera","gameplay","input","passes","memory","renderer","audio"])
        (folder/"capture.json").write_text(json.dumps(game,indent=2))
        with (folder/"motion.png").open("wb") as out:
            offset=0
            while offset is not None:
                buf=c("artifact.read",id=game["artifact"]["id"],offset=offset,bytes=262144)
                out.write(base64.b64decode(buf["data"]))
                offset=buf["next"]
        window=c("runtime.window",attachment=observer,after=watch["status"]["frame"])
        (folder/"window.json").write_text(json.dumps(window,indent=2))
        assert window["measured"]["markerCallbacks"]>0,window["measured"]
        assert window["metrics"]["gauge.world.pace"]["max"]==6,window["metrics"].keys()
        assert window["metrics"]["counter.world.steps"]["delta"]>=45
        opts=dict(attachment=observer,after=watch["status"]["frame"],through=window["window"]["last"],
                  spike="span.world.burst",radius=6)
        detail=c("runtime.window",raw=True,**opts)
        (folder/"spike.json").write_text(json.dumps(detail,indent=2))
        focus=detail["window"]
        assert focus["frames"]==13 and focus["first"]<focus["spike"]["frame"]<focus["last"]
        assert any(m["name"]=="burst" and m["depth"]==1 and m["tick"]==30
                   for frame in detail["raw"]["rows"] for m in frame["markers"])
        trace=run("trace",**opts)
        # New frames continue arriving while the selected interval stays fixed.
        for field in ("first","last","fromTick","toTick","frames","center","spike"):
            assert trace["window"][field]==focus[field]
        offset=0
        with (folder/"motion.trace.json.gz").open("wb") as out:
            while offset is not None:
                block=c("artifact.read",id=trace["artifact"]["id"],offset=offset,bytes=262144)
                out.write(base64.b64decode(block["data"]))
                offset=block["next"]
        with gzip.open(folder/"motion.trace.json.gz","rt") as file:
            doc=json.load(file)
        assert doc["metadata"]["build"]==meta["build"]
        assert doc["metadata"]["instance"]==instance
        events=doc["traceEvents"]
        assert len(events)==trace["events"]
        assert any(e["name"]=="burst" and e["ph"]=="X" and e["args"]["tick"]==30 for e in events)
        assert any(e["name"]=="world.pace (m/s)" and e["ph"]=="C" for e in events)
        if "gpu.total" in detail["metrics"]:
            assert any(e["name"]=="Device frame" for e in events)
        coverage=data["coverage"]
        sim=data["simulation"]
        press=data["input"]["press"]
        release=data["input"]["release"]
        assert data["instance"]==instance and data["build"]==meta["build"]
        assert not data["gap"] and not data["discontinuities"]
        assert press and release and press["serial"]<release["serial"]
        assert sim["movement"]["tick"]==data["input"]["accepted"]["tick"]
        assert sim["movement"]["elapsedMs"]>=0
        assert sim["rest"]["tick"]>data["input"]["released"]["tick"]
        assert sim["maxBraking"]["value"]>29.9 and sim["maxAcceleration"]["value"]>29.9
        assert sim["cameraLagTicks"]==5,sim
        assert len(data["transitions"])>=2 and data["transitions"][0]["transition"]["duration"]>.11
        assert data["audio"] and data["audio"][0]["tick"]==sim["movement"]["tick"]
        assert coverage["firstMotion"] and coverage["firstRest"],str(coverage)[:500]
        assert coverage["firstMotion"]["visibility"]["pixels"]>0
        assert coverage["firstRest"]["tick"]>=sim["rest"]["tick"]
        assert coverage["firstObstruction"]["visibility"]["centerObject"]=="wall"
        assert coverage["firstMotion"]["latencyUpperMs"]>=sim["movement"]["elapsedMs"]
        assert any(v.get("visibility",{}).get("pixels")==0 for v in data["frameRows"])
        result=dict(build=meta["build"],instance=instance,firstTick=sim["movement"]["tick"],
           firstFrame=coverage["firstMotion"]["frame"],restTick=sim["rest"]["tick"],
           restFrame=coverage["firstRest"]["frame"],transitions=data["totalTransitions"],audio=data["totalCues"],
           obstruction=coverage["firstObstruction"]["visibility"]["centerObject"],views=coverage["tested"],
           cameraLag=sim["cameraLagTicks"],samples=data["total"],peak=sim["peakSpeed"]["value"],
           gpu=window["measured"]["gpuFrames"],profiledTicks=window["measured"]["observedTicks"],
           traceEvents=len(events),spike=focus["spike"],scheduling=game["audio"].get("scheduled","unavailable"))
        (folder/"summary.json").write_text(json.dumps(result,indent=2))
        return result
    finally:
        run("close",instance=instance)

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--reuse",action="store_true")
    args=p.parse_args()
    print(json.dumps(test(args.engine.resolve(),args.out.resolve(),args.reuse),indent=2))
