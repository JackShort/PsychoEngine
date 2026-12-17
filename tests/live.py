"""Exercise one sealed WebGPU game through independent CLI, MCP and Psychoscript clients."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time
import uuid
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
from author import Client, root

def test(binary, session, build, out):
    client=Client(binary)
    client.session=session
    run=str(uuid.uuid4())
    out.mkdir(parents=True,exist_ok=True)
    def call(op, **args):
        return client("runtime."+op, **args)
    def change(op, label, **args):
        return call(op,requestKey=run+"/"+label,**args)
    opened=change("open","open",build=build,controls=True,width=1100,height=700)
    instance=opened["instance"]
    try:
        assert change("open","open",build=build,controls=True,width=1100,height=700)["instance"]==instance
        listing=call("list")["instances"]
        assert any(r["instance"]==instance and r["state"]=="running" for r in listing)
        first=change("attach","read",instance=instance)
        link=first["attachment"]
        assert first["access"]=="read"
        try:
            change("input","denied",attachment=link,actions=[{"type":"press","key":"Enter"}])
            raise AssertionError("read-only attachment accepted a write")
        except RuntimeError as e:
            assert "runtime_read_only" in str(e),e
        menu=call("ui",attachment=link)["ui"]
        assert any(r["role"]=="button" and r["id"]=="begin" for r in menu["rows"]),str(menu)[:200]
        change("subscribe","watch",attachment=link,entities=["flight"])
        controls=change("attach","player",instance=instance,access="control")["attachment"]
        actions=[dict(type="press",key="Enter"),dict(type="wait",ms=180),dict(type="down",key="w")]
        pressed=change("input","play",attachment=controls,actions=actions)
        assert change("input","play",attachment=controls,actions=actions)==pressed
        time.sleep(.55)
        observation=client("script.run",source='''
          const r=await call("runtime.query",{attachment:ctx.input.id,entity:"flight",hdrPoints:[[.5,.5]]})
          if(!r.hdr||r.hdr.gpuFrame!==r.stamp.gpuFrame||r.hdr.samples.length!==1)throw Error("missing live HDR point")
          return {build:r.build,instance:r.instance,frame:r.stamp.frame,tick:r.stamp.tick,
              pilot:r.entities.rows[0],speed:r.gameplay.state.speed,gpu:r.renderer.frame,
              physics:r.physics.total,input:r.input.held,cursor:r.input.cursor??null}
        ''',input=dict(id=link),requestKey=run+"/view")["result"]
        assert observation["build"]==build and observation["instance"]==instance
        assert observation["tick"]>0 and observation["speed"]>0 and observation["input"]["moveY"]==1,observation
        cursor=observation.get("cursor")
        if cursor and cursor["mode"]=="captured":
            assert cursor["actual"]=="captured" and cursor["locked"],cursor
        points=[[0,0],[.5,.5],[.1,.9],[.8,.2],[1,1]]
        capture=change("capture","capture",attachment=link,entity="flight",hdrPoints=points)
        (out/"capture.json").write_text(json.dumps(capture,indent=2))
        assert capture["stamp"]["tick"]==capture["gameplay"]["tick"]==capture["viewTick"]
        assert capture["stamp"]["frame"]==capture["presentation"]["stamp"]["frame"]
        assert capture["stamp"]["gpuFrame"]==capture["renderer"]["frame"]
        meta=capture["artifact"]["metadata"]
        assert meta["inputBuild"]==capture["build"]
        assert meta["inputRevision"]==capture["revision"]==capture["artifact"]["revision"]
        assert meta["frame"]==capture["stamp"]["frame"] and meta["gpuFrame"]==capture["stamp"]["gpuFrame"]
        hdr=capture["hdr"]
        assert hdr["gpuFrame"]==capture["stamp"]["gpuFrame"] and hdr["readBytes"]==8*len(points)
        assert len(hdr["samples"])==len(points) and hdr["grade"]==capture["renderer"]["grade"]
        for (u,v),q in zip(points,hdr["samples"]):
            assert abs(q["uv"][0]-u)<1/hdr["width"] and abs(q["uv"][1]-v)<1/hdr["height"]
            assert len(q["rgb"])==3 and min(q["rgb"])>=0 and q["depthMeters"]>0
        color=client("grade.inspect",**{k:hdr[k] for k in ("samples","grade","height","exposure","fov")})
        assert len(color["rows"])==len(points)
        (out/"color-readings.json").write_text(json.dumps(color,indent=2))
        graph=capture["passes"]["graph"]
        assert graph["frame"]==capture["stamp"]["gpuFrame"] and graph["tick"]==capture["stamp"]["tick"]
        assert graph["stages"][-1]["name"]=="interface" and graph["physicalBytes"]>0
        assert capture["artifact"]["kind"]=="image/png" and capture["artifact"]["bytes"]>90000
        assert capture["camera"]["eye"] and capture["memory"]["wasm"] and capture["passes"]["names"]
        assert capture["audio"] and capture["lights"] and capture["input"]["held"]["moveY"]==1
        change("input","release",attachment=controls,actions=[dict(type="up",key="w")])
        if cursor and cursor["mode"]=="captured":
            change("input","relative",attachment=controls,actions=[dict(type="pointer",x=420,y=280),
                dict(type="pointer",x=455,y=274,steps=3),dict(type="wait",ms=250)])
        inputs=call("poll",attachment=link,mode="inputs")
        key=next(e for e in inputs["rows"] if e.get("key")=="KeyW" and e["kind"]=="keydown")
        stream=call("poll",attachment=link,after=key["before"],limit=128)
        assert stream["state"]=="matched" and not stream["gap"]
        moving=[e for e in stream["rows"] if e["input"].get("moveY")==1 and e["watch"]["flight"]["translation"][2]<0 and e.get("presentedBy") and not e["superseded"]]
        assert moving and key["arrival"]<=moving[0]["presentedBy"]
        if cursor and cursor["mode"]=="captured":
            assert any(e["kind"]=="pointerlockchange" and e["locked"] for e in inputs["rows"])
            deltas=[e for e in inputs["rows"] if e["kind"]=="mousemove" and e.get("locked")]
            assert deltas and any(e["dx"] or e["dy"] for e in deltas),deltas
            samples=[e for e in stream["rows"] if e.get("pulse") and
                any(e["pulse"]["values"].get(k) for k in ("lookX","lookY"))]
            assert samples and all(e["prior"]<e["pulse"]["tick"]<=e["tick"] for e in samples)
            assert any(e["inputCursor"]>=deltas[0]["serial"] and e.get("presentedBy") for e in samples)
        (out/"movement.json").write_text(json.dumps({"frames":stream,"inputs":inputs},indent=2))
# Detach all observers before opening an independent MCP connection.
        for n,handle in enumerate((link,controls)):
            detached=change("detach","detach"+str(n),attachment=handle)
            assert detached["detached"]
        time.sleep(1.22)
        rpc={"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"runtime_attach","arguments":dict(instance=instance,session=session,requestKey=run+"/reconnect")}}
        p=subprocess.run([binary,"mcp","--tools","runtime"],input=json.dumps(rpc)+"\n",
                        cwd=root,capture_output=True,text=True,check=True,timeout=10)
        reconnected=json.loads(p.stdout)["result"]["structuredContent"]
        assert reconnected["instance"]==instance and reconnected["build"]==build
        assert reconnected["status"]["tick"]>detached["status"]["tick"]
        later=call("query",attachment=reconnected["attachment"],parts=["gameplay","renderer","passes"])
        assert later["stamp"]["frame"]>capture["stamp"]["frame"]
        assert later["gameplay"]["state"]["speed"]<capture["gameplay"]["state"]["speed"]+.01
        if not later["passes"]["sample"]: assert later["passes"]["unavailable"]
        project=Path(client("session.attach")["project"])
        game=project/"dist"/build
        if not game.is_dir(): game=project/".engine"/"builds"/build
        subprocess.run(["node","tests/standalone.mjs",str(game)],cwd=root,check=True,timeout=55)
        receipt=dict(instance=instance,build=build,cursor=cursor,readOnly=True,input=key,firstFrame=moving[0]["frame"],
           ticks=moving[0]["sampleTicks"],capture=capture["artifact"]["id"],frame=capture["stamp"]["frame"],
           renderer=capture["stamp"]["gpuFrame"],hdr=hdr,tick=capture["stamp"]["tick"],timing=later["passes"]["sample"],
           reconnected=reconnected["status"],standalone=True,independentExport=game.parent.name=="dist",
           passes=[p["name"] for p in graph["stages"]],frameTargets=graph["physicalBytes"],audit=pressed["audit"])
        print(json.dumps(receipt,indent=2))
        (out/"receipt.json").write_text(json.dumps(receipt,indent=2))
    finally:
        change("close","close",instance=instance)

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--session",required=True)
    p.add_argument("--build",required=True)
    p.add_argument("--out",type=Path,default=root/"target/live-proof")
    a=p.parse_args()
    test(a.engine.resolve(),a.session,a.build,a.out)
