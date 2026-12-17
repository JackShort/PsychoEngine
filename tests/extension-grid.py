"""Validate a plugin through public authoring, two GPU profiles and live queries."""
import argparse, base64, copy, json, os, struct, sys, subprocess, time, uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

p=argparse.ArgumentParser()
p.add_argument("folder",type=Path)
p.add_argument("--engine",type=Path,default=root/"target/release/engine")
p.add_argument("--reuse",action="store_true")
args=p.parse_args()
folder=args.folder.resolve()
binary=args.engine.resolve()
if not args.reuse:
    subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/extension-grid.psy","--browser",
                    "--engine",binary,"--out",folder],cwd=root,check=True)
    subprocess.run(["node","tests/extension-grid.mjs",folder],cwd=root,check=True)
report=json.loads((folder/"author.json").read_text())
client=Client(binary,folder/"state")
client.session=report["session"]
key=str(uuid.uuid4())+"/"
inspected=client("plugin.inspect",id="resonance")
plugin=inspected["plugins"][0]
assert len(plugin["gpu"]["passes"])==6 and plugin["gpu"]["estimate"]["vertices"]==1539
assert plugin["gpu"]["estimate"]["invocations"]==1024
(folder/"validated.json").write_text(json.dumps(inspected,indent=2))
def action(op,tag,**a):
    return client("runtime."+op,requestKey=key+tag,**a)
session=action("open","host",build=report["build"],controls=True,width=900,height=540)
instance=session["instance"]
try:
    read=action("attach","read",instance=instance)["attachment"]
    control=action("attach","control",instance=instance,access="control")["attachment"]
    action("input","start",attachment=control,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=250)])
    ranges=[dict(plugin="resonance",resource=name,x=0,y=0,width=w,height=h)
            for name,w,h in (("levels",16,1),("particles",64,1),("field",8,3),("missing",4,1))]
    def verify(r):
        frame=r["stamp"]["gpuFrame"]
        tick=r["stamp"]["tick"]
        ext=r["renderer"]["extensions"]
        assert frame==ext["frame"]==r["passes"]["graph"]["frame"]
        assert r["gameplay"]["tick"]==tick==ext["tick"]
        assert r["hdr"]["gpuFrame"]==frame
        assert r["build"]==report["build"] and r["instance"]==instance
        assert "plugin.resonance.glaze" in r["passes"]["names"]
        rows=r["gpuRanges"]
        for row in rows:
            assert row["gpuFrame"]==frame and row["tick"]==tick
        assert "unavailable" in rows[-1]
        levels,particles,texels=[base64.b64decode(x["data"],validate=True) for x in rows[:3]]
        assert len(texels)==192 and any(texels)
        age=struct.unpack("<4I",levels)
        assert age[0]==struct.unpack("<16f",particles)[3]
        assert age[3]==age[0]+3
        return dict(frame=frame,tick=tick,value=age[0],channels=ext["packages"][0]["channels"])
    a=client("script.run",input={"id":read,"ranges":ranges},requestKey=key+"query",source="""
        return await call("runtime.query",{attachment:ctx.input.id,parts:["gameplay","renderer","passes"],
          gpuRanges:ctx.input.ranges,hdrPoints:[[.5,.5]]})
    """)["result"]
    A=verify(a)
    (folder/"observed.json").write_text(json.dumps(a,indent=2))
    rejected=[]
    for index,changes in enumerate([{"grants":[]},{"broken":True}]):
        manifest=copy.deepcopy(plugin["manifest"])
        if changes.get("broken"):
            manifest["gpu"]["passes"][0]["source"]="invalid syntax"
        try:
            client("plugin.install",id="resonance",manifest=manifest,base=inspected["revision"],
                   grants=changes.get("grants",plugin["grants"]),wasm="",requestKey=key+str(index))
        except RuntimeError as e:rejected.append(str(e))
        else:raise AssertionError("Invalid replacement was accepted")
        assert client("session.attach")["revision"]==inspected["revision"]
    try:
        client("runtime.query",attachment=read,gpuRanges=[dict(**ranges[1],extra=True)]*9)
    except RuntimeError as e:rejected.append(str(e))
    else:raise AssertionError("Invalid range was accepted")
    time.sleep(.32)
    args=dict(attachment=read,gpuRanges=ranges,hdrPoints=[[.5,.5]],parts=["gameplay","renderer","passes"],
              requestKey=key+"capture",session=client.session)
    msg={"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"runtime_capture","arguments":args}}
    rpc=subprocess.run([binary,"mcp","--tools","runtime"],cwd=root,env=client.env,capture_output=True,
                       input=json.dumps(msg)+"\n",text=True,timeout=30,check=True)
    envelope=json.loads(rpc.stdout)
    b=envelope["result"]["structuredContent"]
    (folder/"capture.json").write_text(json.dumps(b,indent=2))
    B=verify(b)
    assert B["tick"]>A["tick"] and B["value"]-A["value"]==B["tick"]-A["tick"],(A,B)
    assert b["artifact"]["kind"]=="image/png"
    result=dict(build=report["build"],instance=instance,first=A,after=B,artifact=b["artifact"],rejected=rejected)
    (folder/"live.json").write_text(json.dumps(result,indent=2))
    print("extension data",A,B,len(rejected),"rejections")
finally:
    action("close","end",instance=instance)
