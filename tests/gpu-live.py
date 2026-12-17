"""Check public PS and MCP telemetry against sealed GPU fixtures.

Run tests/gpu-order.py and tests/gpu-signals.py first. This probe opens an
ordinary game with the development host and closes it even if a check fails.
"""
import argparse
import base64
import json
from pathlib import Path
import struct
import subprocess
from gpu_fixture import Client, root, record, key, digest


def verify(base,engine):
    c = Client(engine,base/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c.session = c("session.open",project=str(base/"game"),branch="main",requestKey=key())["session"]
    order = (base/"order.json").is_file()
    source = base/("order.json" if order else "signals.json")
    builds = json.loads(source.read_text())["builds"]
    materials = not order and "all" in builds
    receipt = builds["ordered" if order else ("all" if materials else "both")]
    build = receipt["build"]
    plan = c("plugin.inspect",revision=receipt["revision"])["gpuOrder"]
    assert plan==receipt["order"]

    def act(op,**args):
        return c("runtime."+op,requestKey=key(),**args)

    instance = act("open",build=build,controls=True,width=768,height=432)["instance"]
    try:
        reader = act("attach",instance=instance)["attachment"]
        controller = act("attach",instance=instance,access="control")["attachment"]
        act("input",attachment=controller,actions=[dict(type="press",key="Enter"),
                                                   dict(type="wait",ms=280)])
        query = dict(attachment=reader,hdrPoints=[[.5,.5]],parts=["gameplay","renderer","passes"])
        if not order:
            query["gpuRanges"]=[dict(plugin="probe",resource="samples",x=0,y=0,width=256 if materials else 128,height=1)]
        ps = c("script.run",requestKey=key(),input=query,
               source='return await call("runtime.query",ctx.input)')["result"]

        act("input",attachment=controller,actions=[dict(type="wait",ms=240)])
        params = dict(name="runtime_capture",arguments=dict(query,session=c.session,requestKey=key()))
        row = dict(id=1,jsonrpc="2.0",method="tools/call",params=params)
        proc = subprocess.run([engine,"mcp","--tools","runtime"],input=json.dumps(row)+"\n",
                              cwd=root,env=c.env,text=True,capture_output=True,timeout=60,check=True)
        mcp = json.loads(proc.stdout)["result"]["structuredContent"]
        assert mcp["artifact"]["kind"]=="image/png"

        def validate(reply):
            stamp=reply["stamp"]
            frame,tick=stamp["gpuFrame"],stamp["tick"]
            ext=reply["renderer"]["extensions"]
            assert reply["build"]==build and reply["instance"]==instance
            assert frame==ext["frame"]==reply["passes"]["graph"]["frame"]==reply["hdr"]["gpuFrame"]
            assert tick==reply["gameplay"]["tick"]==ext["tick"]
            assert ext["order"]==plan
            executed=sorted((p["order"],p["name"]) for package in ext["packages"]
                            for p in package["passes"] if p["executed"])
            labels=[n for n in reply["passes"]["names"] if n.startswith("plugin.") and ".copy." not in n]
            assert labels==[row[1] for row in executed],(labels,executed)
            assert labels==[p["name"] for p in reply["passes"]["graph"]["stages"]
                            if p["name"].startswith("plugin.") and ".copy." not in p["name"]]
            result=dict(frame=frame,tick=tick,passes=labels,rgb=reply["hdr"]["samples"][0]["rgb"])
            if order:
                assert labels[-3:]==["plugin.alpha.base","plugin.z.layer.coat","plugin.alpha.show"]
                expected=[.8,.55,.25]
                assert max(abs(a-b) for a,b in zip(expected,result["rgb"]))<.014
            else:
                buf=reply["gpuRanges"][0]
                assert (buf["gpuFrame"],buf["tick"])==(frame,tick)
                data=struct.unpack("<64f" if materials else "<32f",base64.b64decode(buf["data"],validate=True))

                result["samples"]=[data[i:i+4] for i in range(0,32,4)]
                assert any(tag>0 for x,y,z,tag in result["samples"])
                for x,y,z,tag in result["samples"]:
                    assert min(abs(x*x+y*y+z*z-v) for v in [0,1])<.003
                    assert tag==int(tag)
                if materials:
                    keys=data[32::4]
                    assert len(keys)==8 and any(keys)
                    for i,(kind,(x,y,z,tag)) in enumerate(zip(keys,result["samples"])):
                        assert kind==int(kind) and kind>=0
                        assert (kind>0)==(x*x+y*y+z*z>.5)
                        assert all(lane==kind for lane in data[32+4*i:36+4*i])
                    result["materialIds"] = keys
                resources=sorted(row["id"] for row in reply["renderer"]["allocations"]
                                 if row["id"] in ("plugin.normals","plugin.ids","plugin.materialIds"))
                expected=["plugin.ids","plugin.normals"]
                if materials:
                    expected.insert(1,"plugin.materialIds")
                assert resources==expected
                result["attachments"]=resources
            return result

        a,b = validate(ps),validate(mcp)
        assert b["frame"]>a["frame"] and b["tick"]>a["tick"]
        record(base/"live.json",dict(engineSha256=digest(engine),build=build,
               playerSha256=receipt["playerSha256"],query=a,capture=b,artifact=mcp["artifact"]["kind"]))
        print(build,a["passes"],a["frame"],b["frame"],"passed")
    finally:
        act("close",instance=instance)


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folders",type=Path,nargs="+")
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args = parser.parse_args()
    for folder in args.folders:
        verify(folder.resolve(),args.engine.resolve())
