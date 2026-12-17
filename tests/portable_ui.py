"""G14 from an empty project. Exercise the compiled tree, browser and game replay."""
from pathlib import Path
import argparse, json, sys, subprocess, uuid, time, base64, hashlib, tempfile
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import root,Client

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def row(report,node):
    return next(n for n in report["rows"] if n["id"]==node)

def point(report,node):
    item=row(report,node)
    box=item["clip"]
    scale=report["viewport"]["scale"]
    return {"x":(box["x"]+box["width"]*.5)*scale,"y":(box["y"]+box["height"]*.5)*scale}

def drag(tree,source,dest):
    start=point(tree,source)
    end=point(tree,dest)
    return [{"type":"pointerdown",**start},{"type":"pointermove",**end},{"type":"pointerup",**end}]

def check_contract(c):
    diagnostics={}
    for op,q,phrase in [
        ("ui.transform",{"jsx":"function view(u){\n return <screen><oops></screen>\n}"},"ui/game.jsx:2:"),
        ("ui.test",{"source":{"jsx":"function view(u){return <screen/>}","css":"screen{\n color:#bbbbbb;\n unsupported:1;\n}"}},"ui/game.css line 3"),
        ("ui.bindings",{"controls":{"actions":[{"id":"pickup","key":"KeyW"}]}},"KeyW cannot be assigned")]:
        try:
            c(op,**q)
            raise AssertionError("Expected an error from "+op)
        except RuntimeError as error:
            assert phrase in str(error),error
            diagnostics[op]=phrase
    source={"jsx":"""function view(u){return <screen id="game">
      <button id="take" onPress="take">Take</button>
      <panel id="mask" block/>
      <text id="long">Long title that cannot fit in one line</text>
      <text id="mixed">ספר 42 — مركز\u0378</text>
    </screen>}""",
    "css":"""screen{background:#000;color:#fff}
    #take{position:absolute;top:20px;left:20px;width:180px;height:60px}
    #mask{position:absolute;top:20px;left:90px;width:40px;height:60px;background:#112e44}
    #long{position:absolute;top:118px;left:20px;width:90px;height:18px;font-size:20px;white-space:nowrap}
    #mixed{position:absolute;top:180px;left:20px;width:240px;height:50px}"""}
    viewport={"size":[640,480],"scale":1.2,"textScale":1.15,"safeArea":[12,8,5,16],"pixelRatio":1.5,"locale":"he"}
    trial=c("ui.test",viewport=viewport,source=source)
    tree=trial["ui"]
    take=row(tree,"take")
    assert take["hit"]=="mask" and "mask" in take["overlaps"] and take["hitPoint"]
    assert abs(take["physical"]["width"]-324)<.05
    assert abs(take["contrast"]["ratio"]-21)<.001
    assert row(tree,"long")["overflow"]
    # Include an unassigned scalar to retain a negative test with richer fonts.
    assert row(tree,"mixed")["textStyle"]["rtl"] and "\u0378" in row(tree,"mixed")["fontMissing"]
    x,y=[v*viewport["scale"] for v in take["hitPoint"]]
    replay=c("ui.test",viewport=viewport,source=source,inputs=[{"type":name,"x":x,"y":y} for name in ["pointerdown","pointerup"]])
    pressed=next(e for e in replay["ui"]["trace"] if e["kind"]=="press")
    assert pressed["target"]=="take" and pressed["handled"]
    return dict(diagnostics=diagnostics,geometry={k:take[k] for k in
        ["hit","hitPoint","overlaps","bounds","physical","contrast"]},missing=row(tree,"mixed")["fontMissing"],overflow=True)

def mcp_ui(c):
    requests=[
        ("initialize",{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"folio-ui","version":"1"}}),
        ("notifications/initialized",{}),("tools/list",{}),
        ("tools/call",{"name":"ui_schema","arguments":{"session":c.session}}),
        ("tools/call",{"name":"ui_transform","arguments":{"session":c.session}}),
        ("tools/call",{"name":"ui_bindings","arguments":{"session":c.session,
            "controls":{"actions":[{"id":"speak","key":"KeyE","mouse":0}],"deadzone":.21},
            "remap":{"speak+":{"keys":["KeyQ","KeyE"],"mouse":1,"button":2}}}}),
        ("tools/call",{"name":"ui_test","arguments":{"session":c.session,
             "inputs":[{"type":"key","key":"Enter"},{"type":"model","model":{"phase":"playing","state":{"stamps":0}}}],
             "item":{"list":"volumes","key":93}}})]
    encoded=[]
    for i,(method,params) in enumerate(requests):
        request={"jsonrpc":"2.0","method":method,"params":params}
        if i!=1:request["id"]=i
        encoded.append(json.dumps(request))
    result=subprocess.run([c.binary,"mcp","--session",c.session,"--tools","ui"],input="\n".join(encoded)+"\n",
                          text=True,capture_output=True,cwd=root,env=c.env,timeout=30,check=True)
    rows={r.get("id"):r.get("result",{}) for r in map(json.loads,result.stdout.splitlines())}
    tools=[t["name"] for t in rows[2]["tools"] if t["name"].startswith("ui_")]
    assert all(name in tools for name in ("ui_schema","ui_transform","ui_bindings","ui_test","ui_set","ui_reload"))
    schema,transform,bindings,test=[rows[i]["structuredContent"] for i in range(3,7)]
    assert "WorldSurface" in schema["types"] and schema["types"]==transform["types"]
    assert "__jsx(" in transform["transformed"] and "ui/game.jsx:" in transform["transformed"]
    speak=next(b for b in bindings["bindings"] if b["ref"]=="speak+")
    assert speak["keys"]==["KeyQ","KeyE"] and speak["mouse"]==1 and speak["button"]==2
    assert test["ui"]["item"]["index"]==92 and not test["ui"]["item"]["mounted"]
    return {"tools":tools,"mapped":speak,"types":len(schema["types"]),
            "transform":len(transform["transformed"]),"query":test["ui"]["item"]}

def run(folder,engine,reuse):
    files=[engine,root/"target/client/player_bg.wasm",*sorted((root/"web").glob("*.mjs"))]
    before=[digest(p) for p in files]
    if not reuse:
        subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/folio.psy","--out",folder,
                        "--engine",engine,"--browser"],cwd=root,check=True,timeout=300)
    report=json.loads((folder/"author.json").read_text())
    c=Client(engine,folder/"state")
    c.session=report["session"]
    public=mcp_ui(c)
    public["checks"]=check_contract(c)
    uid=str(uuid.uuid4())
    def change(op,**params):
        return c(op,requestKey=uid+'/'+str(uuid.uuid4()),**params)
    def evidence(data,name):
        start=0
        with (folder/(name+".png")).open('wb') as f:
            while start is not None:
                p=c("artifact.read",id=data["artifact"]["id"],offset=start,bytes=262144)
                f.write(base64.b64decode(p["data"]))
                start=p["next"]
        (folder/(name+".json")).write_text(json.dumps(data,indent=2))
    viewport={"size":[1050,700]}
    play={"phase":"playing","state":{"answer":"","stamps":0}}
    actions=[dict(type='key',key='Enter'),dict(type='model',model=play)]
    def replay():
        return c("ui.test",viewport=viewport,inputs=actions)
    tree=replay()["ui"]
    assert tree["stack"]==["hud","inventory"]
    actions+=drag(tree,"book-2","slot")
    actions+=[{"type":"focus","node":"talk"},{"type":"key","key":"Enter"}]
    assert replay()["ui"]["focus"]=="east"
    actions+=[{"type":"key","key":"Enter"},{"type":"activate","node":"stamp"}]
    r=replay()
    assert r==replay(),"deterministic interface replay"
    assert r["ui"]["state"]["placed"]==2 and r["ui"]["state"]["answer"]=="east"
    assert r["commands"][-1]["name"]=="stamp"
    assert r["ui"]["digest"]==c("ui.test",snapshot=r["snapshot"])["ui"]["digest"]
    assert r["draw"]["images"]==2 and r["draw"]["dropCount"]==0
    assert {"role":"button","id":"stamp"}.items()<=next(n for n in r["semantics"] if n["id"]=="stamp").items()
    assert r["timeline"][-1]["source"]=="direct experiment"
    item={"list":"volumes","key":93}
    recorded=c("ui.test",viewport=viewport,inputs=actions[:2]+[
        {"type":"reveal","node":"volumes","key":93},
        {"type":"focus","node":"book-93"},{"type":"gamepad","key":"DPadDown"}],item=item)
    assert recorded["ui"]["focus"]=="book-94" and recorded["ui"]["item"]["visible"]
    assert recorded["timeline"][-1]["source"]=="recorded device"
    (folder/"deterministic-ui.json").write_text(json.dumps(r,indent=2))
    print("Replayed UI input",r["ui"]["digest"],flush=True)
    opened=change("runtime.open",build=report["build"],width=1050,height=700,controls=True)
    instance=opened["instance"]
    try:
        channel=change("runtime.attach",instance=instance,access="control")["attachment"]
        def ui(**params):
            return c("runtime.ui",attachment=channel,limit=100,**params)["ui"]
        def check(expect,timeout=5):
            stop=time.monotonic()+timeout
            while True:
                view=ui()
                if expect(view):return view
                if time.monotonic()>stop:raise AssertionError(str((view.get("stack"),view.get("state"),view.get("trace",[])[-2:]))[:900])
                time.sleep(.045)
        def interact(*batch):
            return change("runtime.input",attachment=channel,actions=list(batch))["receipts"]
        def capture(label):
            result=change("runtime.capture",attachment=channel,parts=["camera","ui","input","renderer","gameplay","memory"])
            assert result["ui"]["stamp"]["frame"]==result["stamp"]["frame"]
            assert result["ui"]["stamp"]["tick"]==result["stamp"]["tick"]
            evidence(result,label)
            print(label,result["stamp"]["tick"],result["ui"]["stack"],result["ui"]["focus"],flush=True)
            return result
        def click(id):
            interact({"type":"click","node":id})
        menu=check(lambda t:t.get("focus")=="begin")
        assert menu["backend"]=="rust-taffy"
        first=row(menu,"seal")["style"]["transform"]
        check(lambda t:first!=row(t,"seal")["style"]["transform"])
        time.sleep(.74)
        capture("opening")
        interact({"type":"press","key":"Enter"})
        bag=check(lambda t:"inventory" in t["stack"])
        assert bag["windows"]["volumes"]["total"]==120
        capture("inventory")
        start=point(bag,"book-2")
        end=point(bag,"slot")
        interact({"type":"pointer",**start},{"type":"pointerdown"},{"type":"wait","ms":120},
                 {"type":"pointer","steps":8,**end},{"type":"pointerup"})
        done=check(lambda t:t["state"]["placed"]==2)
        assert done["focus"]=="book-2"
        assert row(done,"book-2")["props"]["selected"]
        print("Physical drag accepted",flush=True)
# Author a replacement in a separate branch, keeping the original checkout unchanged.
        branch=Client(engine,folder/"state")
        branch.session=branch("session.open",project=report["project"],requestKey=uid+"/revision")["session"]
        src=branch("ui.read")
        original=src["source"]
        def build(source):
            key=str(uuid.uuid4())
            rev=branch("ui.set",source=source,base=branch("session.attach")["revision"],requestKey=key+"/edit")["revision"]
            job=branch("build.create",revision=rev,requestKey=key+"/build")
            data=branch("job.wait",job=job["id"])
            assert data["state"]=="succeeded",str(data)[:500]
            return data["build"]
        edited={**original,"jsx":original["jsx"].replace("Speak to the courier","Consult the courier"),"theme":"ember"}
        buildId=build(edited)
        result=change("ui.reload",attachment=channel,build=buildId)
        live=check(lambda t:t["package"]==result["after"] and t["revision"]==2)
        assert live["state"]==done["state"] and live["focus"]==done["focus"]
        assert row(live,"talk")["text"]=="Consult the courier"
        assert live["viewport"]["theme"]=="ember"
        capture("updated")
        broken=build({**edited,"css":edited["css"]+"\n#inventory {display:broken;}"})
        try:
            change("ui.reload",attachment=channel,build=broken)
            raise AssertionError("invalid layout succeeded")
        except RuntimeError as e:
            assert "unsupported display" in str(e),e
        assert ui()["package"]==result["after"]
        print("Live UI preserved during rejected replacement",flush=True)
        cursor=point(live,"volumes")
        interact({"type":"pointer",**cursor},{"type":"wheel","y":1458})
        scrolled=check(lambda t:t["windows"]["volumes"]["index"]>10)
        assert all(n["id"]!="book-2" for n in scrolled["rows"])
        unmounted=ui(item=item)["item"]
        assert not unmounted["mounted"] and unmounted["index"]==92 and unmounted["available"]
        reveal=interact({"type":"reveal","node":"volumes","key":93})[0]
        assert reveal["source"]=="browser input" and reveal["observation"]["after"]["visible"]
        click("book-93")
        check(lambda t:t["state"]["chosen"]==93 and t["focus"]=="book-93")
        marked=ui(item=item,details=True)
        assert marked["item"]["selected"] and marked["mirror"]["active"]=="a11y-book-93"
        assert row(marked["mirror"],"book-93")["aria"]["pressed"]=="true"
        assert all(r["tabIndex"]<0 for r in marked["mirror"]["rows"])
        assert not any(n["id"]=="stamp" for n in marked["mirror"]["rows"])
        pad=interact({"type":"gamepad","key":"DPadDown"})[0]
        assert pad["source"]=="direct experiment"
        check(lambda t:t["focus"]=="book-94")
        assert ui(item=item)["item"]["selected"]
        capture("reveal")
        # The handler is syntactically valid and does not run during mounting.
        # Its failed command must never reach the simulation.
        before_fault=ui()
        fault=edited["jsx"].replace('if(e.action==="talk")s.screen="talk"',
                      'if(e.action==="talk"){emit("stamp");throw Error("Invalid courier action")}')
        assert fault!=edited["jsx"]
        faulty=build({**edited,"jsx":fault})
        swapped=change("ui.reload",attachment=channel,build=faulty)
        check(lambda t:t["package"]==swapped["after"])
        click("talk")
        restored=check(lambda t:t["package"]==result["after"] and t.get("rejectedEdit"))
        rejection=restored["rejectedEdit"]
        assert rejection["trigger"]["action"]=="talk" and rejection["trigger"]["source"].startswith("ui/game.jsx:")
        assert rejection["rejected"]==swapped["after"] and "Invalid courier action" in rejection["reason"]
        assert restored["state"]==before_fault["state"] and restored["focus"]==before_fault["focus"]
        assert row(restored,"volumes")["scroll"]==row(before_fault,"volumes")["scroll"]
        assert restored["bindings"]["state"]["stamps"]==0
        print("Rejected late handler, restored the active scroll owner and discarded its command",flush=True)
        click("talk")
        check(lambda t:"dialogue" in t["stack"])
        capture("dialogue")
        interact({"type":"tab"})
        check(lambda t:t["focus"]=="west")
        interact({"type":"press","key":"Enter"})
        check(lambda t:t["bindings"].get("state",{}).get("answer")=="west")
        click("stamp")
        live=check(lambda t:t["bindings"]["state"]["stamps"]==1)
        assert live["bindings"]["state"]["volume"]==2
        frame=capture("interactive")
        assert frame["gameplay"]["state"]["stamps"]==1 and frame["renderer"]["interface"]["draw"]["dropCount"]==0
        assert frame["ui"]["backend"]=="rust-taffy"
        assert any(e.get("kind")=="pointerdown" and e.get("owner")=="interface" for e in frame["input"]["devices"])
        assert any(e.get("key")=="Enter" and e.get("focus")=="west" and e.get("nextFocus")=="stamp" for e in frame["input"]["devices"])
        assert any(any(h.get("action")=="stamp" for h in e.get("handlers",[])) for e in frame["ui"]["trace"])
        label=row(frame["ui"],"label")
        assert not label["clipped"] and label["bounds"]["height"]<54 and label["depth"]>0,label
        click("bag-button")
        check(lambda t:"inventory" in t["stack"])
        interact({"type":"viewport","width":460,"height":800},
                 {"type":"preview","locale":"de","textScale":1.08,"theme":"tide","reducedMotion":True})
        narrow=check(lambda t:t["viewport"]["size"][0]==460 and t["viewport"]["locale"]=="de")
        assert any(n["text"]=="Sammlungsverzeichnis" for n in narrow["rows"])
        capture("localized")
        interact({"type":"preview","locale":"he","safeArea":[14,12,18,12],"contrast":True})
        rtl=check(lambda t:t["viewport"]["locale"]=="he" and t["viewport"]["safeArea"]==[14,12,18,12])
        assert row(rtl,"close")["textStyle"]["rtl"]
        assert row(rtl,"close")["bounds"]["x"]<230
        assert row(rtl,"inventory")["bounds"]["y"]>=14
        capture("rtl")
        assert interact({"type":"push","title":"Preview","description":"Independent scope"})[0]["source"]=="direct experiment"
        check(lambda t:"experiment" in t["stack"])
        interact({"type":"pop"})
        check(lambda t:"experiment" not in t["stack"])
        assert before==[digest(p) for p in files],"engine or player changed during acceptance"
        proof=dict(build=report["build"],revision=report["revision"],mcp=public,reload=buildId,invalid=broken,
            ui=r["ui"]["digest"],unchanged=before[0:2],frames=frame["stamp"],focus=live["focus"],
            screen=live["stack"],events=live["trace"][-6:],actions=r["commands"],viewport=narrow["viewport"],
            reveal=reveal["observation"],mirror=marked["mirror"],rtl=rtl["viewport"],controller=pad["source"],
            rejectedHandler=faulty,rejection=rejection,deviceTrace=frame["input"]["devices"][-8:])
        (folder/"ui-proof.json").write_text(json.dumps(proof,indent=2))
        print("Verified portable UI",report["build"],flush=True)
    finally:
        change("runtime.close",instance=instance)
if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--out",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--reuse",action="store_true")
    args=parser.parse_args()
    out=(args.out or Path(tempfile.mkdtemp(dir=root/"target",prefix="folio-"))).resolve()
    print("Test project",out,flush=True)
    run(out,args.engine.resolve(),args.reuse)
