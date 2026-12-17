"""Run a GPU-only plugin scaffold, inspect live storage and prove clean removal."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import base64
import json
import struct

from plugin_packages import CLI, KIND, ROOT, digest


def capture(c, build, output, active):
    instance = c("runtime.open",True,build=build,controls=True,width=768,height=432)["instance"]
    try:
        reader = c("runtime.attach",True,instance=instance)["attachment"]
        operator = c("runtime.attach",True,instance=instance,access="control")["attachment"]
        def send(*events):
            c("runtime.input",True,attachment=operator,actions=list(events))
        send({"type":"press","key":"Enter"},{"type":"wait","ms":350})
        ranges = [{"plugin":"signal","resource":"vertices","x":0,"y":0,"width":48,"height":1}]
        q = {"attachment":reader, "parts":["renderer","passes","gameplay","camera"], "hdrPoints":[[0.5,0.5]],
             "gpuRanges":ranges}
        initial = c("script.run",True,input=q,source='return await call("runtime.query",ctx.input)')["result"]
        send({"type":"wait","ms":320})
        image = c("runtime.capture",True,**q)
        path = output / ("installed.png" if active else "removed.png")
        with path.open("wb") as f:
            offset = 0
            while offset is not None:
                part = c("artifact.read",id=image["artifact"]["id"],offset=offset,bytes=262144)
                f.write(base64.b64decode(part["data"],validate=True))
                offset = part["next"]
        def sample(record):
            stamp = record["stamp"]
            row = record["gpuRanges"][0]
            assert row["gpuFrame"] == stamp["gpuFrame"] == record["hdr"]["gpuFrame"]
            assert row["tick"] == stamp["tick"] == record["gameplay"]["tick"]
            stages = [key for key in record["passes"]["names"] if key.startswith("plugin.signal.")]
            camera = record["camera"]
            # The packed fourth eye component is elapsed time.
            data = {"gpuFrame":row["gpuFrame"],"tick":row["tick"],"stages":stages,
                    "range":row,"hdr":record["hdr"],
                    "camera":{"eye":camera["eye"][:3],"target":camera["target"][:3],"fov":record["hdr"]["fov"]}}
            if not active:
                assert not stages and "unavailable" in row
                return data
            assert row["encoding"] == "base64" and row["byteOrder"] == "little" and row["bytes"] == 48
            values = struct.unpack("<12f",base64.b64decode(row["data"],validate=True))
            assert values[0::4] == (-1,1,0) and values[2::4] == (0,0,0) and values[3::4] == (1,1,1)
            assert 1.24 <= values[1] <= 1.76 and abs(values[1]+1.6-values[9]) < 1e-5
            assert "plugin.signal.draw" in stages
            resident = record["renderer"]["extensions"]
            assert resident["frame"] == row["gpuFrame"] and resident["tick"] == row["tick"]
            assert resident["packages"][0]["id"] == "signal"
            data["vertices"] = values
            return data
        snapshots = [sample(initial), sample(image)]
        assert snapshots[1]["tick"] > snapshots[0]["tick"]
        if active:
            assert snapshots[0]["vertices"] != snapshots[1]["vertices"]
        return {"build":build,"image":path.name,"sha256":digest(path),"query":snapshots[0],"capture":snapshots[1]}
    finally:
        c("runtime.close",True,instance=instance)


def run(engine, tmp, output):
    c = CLI(engine,tmp)
    host, wasm = digest(c.engine), digest(ROOT / "target/client/player_bg.wasm")
    base = c.open(tmp / "game")
    camera = """function step(frame) {
  return {camera:{eye:[0,2.5,6],target:[0,2.25,0],fov:40}}
}
return {step}"""
    prepared = c("scene.patch",True,base=base,ops=[
         {"op":"terrain.configure","value":{"form":"flat","water":"dry"}},
         {"op":"script.set","id":"game","source":camera}])["revision"]
    source = tmp / "signal"
    scaffold = c(KIND+"create",True,id="signal",path=str(source),template="gpu")
    approved = {"signal":["gpu.frame","gpu.compute","gpu.storage","gpu.render"]}
    assert set(scaffold["release"]["permissions"]) == set(approved["signal"])
    installed = c(KIND+"install",True,base=prepared,path=str(source),allow=approved)
    pin = installed["details"]["lock"]["signal"]
    authoring = c("plugin.inspect",id="signal")["plugins"][0]["gpu"]
    assert authoring["estimate"]["invocations"] == 6 and authoring["estimate"]["vertices"] == 3
    def build(revision):
        queued = c("build.create",True,revision=revision)
        ready = c("job.wait",job=queued["id"])
        assert ready["state"] == "succeeded", ready
        return ready["build"]
    active = capture(c,build(installed["revision"]),output,True)
    removed = c(KIND+"remove",True,id="signal",base=installed["revision"])
    assert not c(KIND+"list")["lock"]
    baseline = capture(c,build(removed["revision"]),output,False)
    assert active["capture"]["camera"] == baseline["capture"]["camera"]
    center = active["capture"]["hdr"]["samples"][0]
    assert abs(center["depthMeters"]-6.0) < .12, center
    assert all(abs(got-want) < .04 for got,want in zip(center["rgb"],[.12,1.2,.9])), center
    assert baseline["capture"]["hdr"]["samples"][0]["depthMeters"] > 9
    assert active["sha256"] != baseline["sha256"]
    assert host == digest(c.engine) and wasm == digest(ROOT / "target/client/player_bg.wasm")
    return {"engineSha256":host,"playerSha256":wasm,"pin":pin,"authoring":authoring,
            "installed":active,"removed":baseline}


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out",type=Path)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    args = parser.parse_args()
    output = args.out.resolve()
    output.mkdir(parents=True,exist_ok=True)
    with TemporaryDirectory(prefix="gpu-package-",dir=ROOT / "target") as directory:
        proof = run(args.engine,Path(directory),output)
        (output / "report.json").write_text(json.dumps(proof,indent=2)+"\n")
        print(proof["installed"]["build"],proof["removed"]["build"])
