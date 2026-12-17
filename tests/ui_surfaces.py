"""Build and play an agent-authored perspective UI on a private Folio branch."""
import argparse,base64,json,subprocess,sys,tempfile,time,uuid
from pathlib import Path
from portable_ui import Client,digest,root,row

def run(folder,engine):
    project=json.loads((folder/"author.json").read_text())
    c=Client(engine,folder/"state")
    uid="panel/"+str(uuid.uuid4())
    def change(op,**data):
        return c(op,requestKey=uid+"/"+str(uuid.uuid4()),**data)
    c.session=change("session.open",project=project["project"])["session"]
    ps=(root/"tests/fixtures/panel-check.psy").read_text()
    result=change("script.run",source=ps,input={})["result"]
    print("Inspected JSX, tested projection and replay",result["sample"]["digest"],flush=True)
    job=c("job.wait",job=result["job"])
    assert job["state"]=="succeeded",job
    bid=job["build"]
    destination=Path(project["project"])/"dist"/bid
    if not destination.exists():change("export.web",build=bid,path="dist/"+bid)
    assert c("build.verify",build=bid)["verified"]>4
    files=json.loads((destination/"manifest.json").read_text())["files"]
    out=folder/("panel-"+bid)
    out.mkdir(exist_ok=True)
    record={"build":bid,"revision":result["revision"],"proof":result["sample"],"images":{},
            "engineSha256":digest(engine),"programSha256":digest(root/"tests/fixtures/panel-check.psy"),
            "assets":{k:files[k]["sha256"] for k in ("player_bg.wasm","interface.pui")}}
    print("Sealed UI build",bid,flush=True)
    opened=change("runtime.open",build=bid,width=960,height=600,controls=True)
    instance=opened["instance"]
    try:
        attachment=change("runtime.attach",instance=instance,access="control")["attachment"]
        def wait(ready):
            until=time.monotonic()+12
            while True:
                t=c("runtime.ui",attachment=attachment,details=True)["ui"]
                if ready(t):return t
                if time.monotonic()>=until:
                    raise AssertionError(str((t.get("state"), t.get("focus"),t.get("mirror"),t.get("trace",[])[-2:]))[:1800])
                time.sleep(.06)
        def click(name):
            action=change("runtime.input",attachment=attachment,actions=[{"type":"click","node":name}])
            assert action["receipts"][0]["source"]=="browser input"
        def capture(name):
            frame=change("runtime.capture",attachment=attachment,parts=["ui","renderer","gameplay"])
            tree=frame["ui"]
            assert tree["stamp"]["frame"]==frame["stamp"]["frame"]
            draw=frame["renderer"]["interface"]["draw"]
            assert draw["worldSurfaces"]==1 and draw["dropCount"]==0,draw
            jitter=frame["renderer"]["jitter"][1:3]
            offset=frame["renderer"]["interface"]["sceneDepthOffset"]
            assert offset==[jitter[0]*.5,jitter[1]*-.5]
            path=out/(name+".png")
            start=0
            with path.open("wb") as f:
                while start is not None:
                    chunk=c("artifact.read",id=frame["artifact"]["id"],offset=start,bytes=262144)
                    f.write(base64.b64decode(chunk["data"]))
                    start=chunk["next"]
            record["images"][name]={"sha256":digest(path),"frame":tree["stamp"]["frame"],
                    "tick":tree["stamp"]["tick"],"stamps":frame["gameplay"]["state"]["stamps"],
                    "draw":draw,"projected":row(tree,"claim")["surface"],"hit":row(tree,"claim")["hitPoint"],
                    "jitter":jitter,"depthOffset":offset}
            print("Captured",name,tree["stamp"]["frame"],flush=True)
        wait(lambda t:t["focus"]=="begin")
        click("begin")
        before=wait(lambda t:t["focus"]=="claim")
        assert row(before,"claim")["accessibleName"]=="Stamp ticket"
        assert row(before["mirror"],"claim")["aria"]["pressed"]=="false"
        assert "verb" not in before["readingOrder"]
        capture("ticket")
        samples=[]
        for _ in range(8):
            frame=c("runtime.query",attachment=attachment,parts=["ui","renderer"])
            interface=frame["renderer"]["interface"]
            jitter=frame["renderer"]["jitter"][1:3]
            offset=interface["sceneDepthOffset"]
            assert offset==[jitter[0]*.5,jitter[1]*-.5]
            corners=row(frame["ui"],"claim")["surface"]["corners"]
            expected=record["images"]["ticket"]["projected"]["corners"]
            # Re-evaluating an interpolated f32 camera can round by a few
            # ULPs even with a stationary subject. Keep this below 1/1000 px.
            drift=max(abs(a-b) for p,q in zip(expected,corners) for a,b in zip(p,q))
            assert drift<.001,(frame["renderer"]["internal"],corners,expected)
            samples.append(dict(frame=frame["stamp"]["frame"],jitter=jitter,offset=offset,corners=corners,
                                internal=frame["renderer"]["internal"],maxAxisPixels=drift))
        assert len(set(tuple(r["jitter"]) for r in samples))>=2
        record["stationary"]=samples
        click("claim")
        after=wait(lambda t:t["state"]["active"] and t["bindings"]["state"]["stamps"]==1)
        assert row(after["mirror"],"claim")["aria"]["pressed"]=="true"
        stamped=row(after["mirror"],"total")
        assert stamped["aria"]["live"]=="polite" and stamped["name"]=="1 stamp"
        capture("stamped")
        assert record["images"]["ticket"]["stamps"]==0 and record["images"]["stamped"]["stamps"]==1
        picked=after["state"]["picked"]
        assert picked["id"]=="ticket" and .3<picked["uv"][0]<.7 and .6<picked["uv"][1]<1,picked
        record["interaction"]={"event":next(e for e in after["trace"] if e["kind"]=="press" and e["target"]=="claim"),
                        "pick":picked,"label":row(after["mirror"],"claim"),"announcement":stamped}
        # Compare a depth-tested panel with the identical always-visible pose.
        def key(name):
            change("runtime.input",attachment=attachment,actions=[{"type":"press","key":name}])
        key("o")
        wait(lambda t:t["state"]["behind"])
        capture("occluded")
        key("d")
        wait(lambda t:t["state"]["always"])
        capture("overlay")
        key("o")
        wait(lambda t:not t["state"]["behind"])
        click("visitor")
        editor=wait(lambda t:t["mirror"]["editing"])["mirror"]
        assert editor["focus"]=="composition" and editor["entry"]["label"]=="Visitor name"
        record["editing"]={"focus":editor["focus"],"label":editor["entry"]["label"]}
    finally:
        change("runtime.close",instance=instance)
    path=out/"surface.json"
    path.write_text(json.dumps(record,indent=2))
    subprocess.run(["node","tests/ui-browser.mjs",destination,path],cwd=root,check=True,timeout=120)
    print("Verified perspective UI",path)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--folio",type=Path,help="Reuse a private portable_ui.py Folio project")
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=parser.parse_args()
    folder=(args.folio or Path(tempfile.mkdtemp(dir=root/"target",prefix="folio-panel-"))).resolve()
    if not args.folio:
        subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/folio.psy",
                        "--out",folder,"--engine",args.engine.resolve(),"--browser"],cwd=root,check=True)
    run(folder,args.engine.resolve())
