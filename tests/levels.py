"""Author a two-level game and a Wasm extension through the public contract."""
import argparse
import copy
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
UI = {
    "jsx": """
function view(v) {
  if (v.game.phase === "menu") return <screen id="title">
    <button id="begin" autofocus onPress="start">Begin</button>
  </screen>
  return <screen id="hud">
    <text id="location">{v.game.level?.id || "Start"}</text>
    <button id="save" autofocus onPress="save">Save</button>
    <button id="load" onPress="load">Load</button>
    <button id="replay" onPress="replay">Replay</button>
    <button id="side" onPress="side">Side camera</button>
    <button id="base" onPress="base">Game camera</button>
    <button id="return" onPress="menu">Menu</button>
  </screen>
}
function handle(e,s,v) {
  if(e.action==="start")command("start")
  if(e.action==="save")command("save")
  if(e.action==="load")command("load")
  if(e.action==="menu")command("menu")
  if(e.action==="replay")command("replay")
  if(e.action==="side")command("camera",{id:"vaultLens",cut:true})
  if(e.action==="base")command("camera",{cut:true})
}
""",
    "css": """
screen{padding:16px;gap:8px}
button{background:#23242b;color:white;height:42px;width:120px}
button:focus{background:#366852}
"""
}


def sample(doc, language):
    text = (ROOT / "docs" / (doc + ".md")).read_text()
    return text.split("```" + language + "\n")[1].split("```")[0]


def live(call, build):
    """Use the live host's public input, query and capture commands."""
    instance = call("runtime.open",build=build,controls=True,width=880,height=560,
                    requestKey="live-open")["instance"]
    try:
        link = call("runtime.attach",instance=instance,access="control",
                    requestKey="live-attach")["attachment"]

        def press(key):
            call("runtime.input",attachment=link,actions=[dict(type="press",key=key)],
                 requestKey="live-press-"+key)

        def inspect(predicate):
            until = time.monotonic()+12
            while time.monotonic() < until:
                view = call("runtime.query",attachment=link,parts=["entities","gameplay"])
                if predicate(view["gameplay"]["hud"]):
                    return view
                time.sleep(.04)
            raise AssertionError(json.dumps(view["gameplay"]["hud"])[:700])

        press("Enter")
        first = inspect(lambda hud: hud["tick"] > 3)
        assert {e["id"] for e in first["entities"]["rows"]} == {"camera","hero","key"}
        press("Space")
        inspect(lambda hud: hud["play"]["pass"])
        press("KeyE")
        moved = inspect(lambda hud: hud["play"]["room"] == "vault")
        assert {e["id"] for e in moved["entities"]["rows"]} == {"camera","hero","gate","vaultLens"}
        frame = call("runtime.capture",attachment=link,entity="gate",
                     parts=["entities","gameplay","lights","renderer","physics"],
                     requestKey="live-frame")
        hud = frame["gameplay"]["hud"]
        assert hud["tick"] == frame["stamp"]["tick"]
        assert hud["play"]["level"]["serial"] == 2 and hud["play"]["pass"]
        assert frame["entities"]["rows"][0]["id"] == "gate"
        assert frame["artifact"]["kind"] == "image/png" and frame["artifact"]["bytes"] > 5000
        assert abs(frame["lights"]["environment"]["fog"] - .12) < .001
        assert frame["physics"]["total"] == 2
        return dict(visible="gate",capture=True,actors=2,tick=hud["tick"])
    finally:
        call("runtime.close",instance=instance,requestKey="live-close")


def exercise(binary, temp, client, trace, browser):
    project = temp / "trip"
    env = dict(os.environ, ENGINE_STATE=str(temp / "sessions"))
    env.pop("ENGINE_SOCKET", None)
    if client:
        home = temp / "engine"
        (home / "target").mkdir(parents=True)
        (home / "target" / "client").symlink_to(client, target_is_directory=True)
        for folder in ["web", "tests", "tools"]:
            (home / folder).symlink_to(ROOT / folder, target_is_directory=True)
        env["ENGINE_HOME"] = str(home)
    session = None

    def call(op, reject=None, **args):
        if session:
            args["session"] = session
        p = subprocess.run([binary, op, json.dumps(args)], capture_output=True, text=True,
                           env=env, cwd=ROOT, timeout=150)
        if reject is not None:
            assert p.returncode and reject in p.stdout + p.stderr, (op, p.stdout[:800], p.stderr[:800])
            return None
        assert not p.returncode, (op, p.stdout[:1300], p.stderr[:800])
        return json.loads(p.stdout)

    call("project.create", path=str(project), template="blank", requestKey="new")
    session = call("session.open", project=str(project), requestKey="open")["session"]
    assert call("plugin.inspect")["host"]["profile"] == "integer-v1"
    assert not call("level.inspect")["enabled"]
    levels = json.loads(sample("levels", "json"))
    plugin = json.loads(sample("plugins", "json"))
    game = sample("levels", "js")
    levels[0]["value"]["sdk"] = {"version": 1}
    levels[-1]["value"]["scenes"]["vault"]["camera"] = "camera"
    levels.append({"op":"create","id":"vaultLens","tags":["vault"],"at":[9,5,9],
                   "components":{"Camera":{"target":[0,2,0],"fov":66}}})
    game = game.replace("  if (f.level.pending)", """
  result.plugins = {total:{plugin:"score",args:[42]}}
  if (f.plugins.total) result.ui.quote = f.plugins.total.value
  if (f.level.pending)""")
    operations = levels + [plugin, {"op":"script.set","id":"game","source":game},
                           {"op":"ui.set","source":UI}]
    overlay = call("script.run",requestKey="author",input=operations,source="""
       const scene = await call("scene.patch",{base:ctx.revision,ops:ctx.input,requestKey:"scene"})
       const layout = await call("level.inspect",{revision:scene.revision})
       const sample = await call("plugin.run",{revision:scene.revision,id:"score",args:[42],tick:12})
       return {revision:scene.revision,layout,result:sample.report.result}
    """)["result"]
    rev = overlay["revision"]
    assert overlay["result"] == {"plugin":"score","value":54,"output":[1]}, overlay
    scenes = {row["id"]:row for row in overlay["layout"]["scenes"]}
    assert scenes["shore"]["folder"] == "" and scenes["vault"]["folder"].startswith("levels/")
    assert scenes["shore"]["actors"] == scenes["vault"]["actors"] == 2
    members = call("level.members",id="vault")["rows"]
    assert {r["id"] for r in members} == {"camera","hero","gate","vaultLens"}
    heights = call("terrain.sample",level="vault",points=[[0,0]])["samples"]
    assert abs(heights[0]["height"] - .3) < .001, heights
    assert call("project.validate")["verdict"] == "pass"
    bad = copy.deepcopy(plugin)
    bad.pop("op")
    bad["manifest"]["capabilities"].remove("time.tick")
    call("plugin.install",base=rev,dryRun=True,reject="undeclared capability time.tick",**bad)
    bad["manifest"]["capabilities"].append("time.tick")
    bad["grants"].remove("request.read")
    call("plugin.install",base=rev,dryRun=True,reject="capability denied",**bad)
    assert call("session.attach")["revision"] == rev
    run = call("run.start",revision=rev,seat=0,requestKey="start")["run"]
    commands = []
    for tick,axes in [(1,{"collect":1}),(2,{"travel":1}),(3,{}),
                      (96,{"travel":1}),(97,{}),(122,{"restartRoom":1}),(123,{})]:
        command = dict(id="cmd-"+str(tick),action="input",input=axes,tick=tick,seat=0)
        call("run.input",run=run,expectedTick=0,command=command,requestKey=command["id"])
        commands.append(command)

    def advance(start, end, key):
        call("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=key)
        return call("play.inspect",run=run)

    waiting = advance(0,3,"waiting")["level"]
    assert waiting["id"] == "shore" and waiting["pending"]["at"] == 5
    snap = call("run.snapshot",run=run,expectedTick=3,requestKey="save")["snapshot"]
    inside = advance(3,8,"inside")
    assert inside["level"]["id"]=="vault"
    assert inside["level"]["refs"]["key"]["status"] == "unloaded"
    assert inside["state"] == {"pass":True,"place":"Vault"}, inside
    assert inside["plugins"]["total"]["value"] == 50
    assert inside["ui"]["quote"] == 49
    actors = call("play.actors",run=run)["rows"]
    assert {a["id"] for a in actors} == {"hero","gate"}
    call("run.restore",run=run,snapshot=snap,expectedTick=8,requestKey="restore")
    assert advance(3,8,"again") == inside
    final = advance(8,155,"round-trip")
    assert final["level"]["id"] == "shore" and final["level"]["serial"] == 4
    assert final["level"]["refs"]["hero"]["handle"]["generation"] == 2
    assert final["state"]["pass"] is False
    route = {"id":"checkpoint","seat":0,"commands":commands,"ticks":8,
             "expect":{"level":"vault","level/refs/key/status":"unloaded","state/pass":True,
                       "events/level.loaded":1}}
    assert call("route.play",route=route,revision=rev,requestKey="proof")["verdict"]=="pass"
    ledger = call("run.recording",run=run)["recording"]
    details = dict(cli=True,psychoscript=True,rollback=True,refusals=2,serial=4)

    with subprocess.Popen([binary,"mcp","--tools","plugin,level"],env=env,text=True,
                          stdin=subprocess.PIPE,stdout=subprocess.PIPE) as proc:
        def rpc(method,params,index=None):
            message = dict(jsonrpc="2.0",method=method,params=params)
            if index is not None:
                message["id"] = index
            print(json.dumps(message),file=proc.stdin,flush=True)
            if index is not None:
                return json.loads(proc.stdout.readline())["result"]
        rpc("initialize",{"protocolVersion":"2025-11-25","capabilities":{},
                          "clientInfo":{"name":"levels","version":"1"}},1)
        rpc("notifications/initialized",{})
        read = rpc("tools/call",{"name":"level_inspect","arguments":{"session":session}},2)
        assert read["structuredContent"] == overlay["layout"],read
        compute = rpc("tools/call",{"name":"plugin_run","arguments":{
            "session":session,"id":"score","args":[42],"tick":12}},3)
        assert compute["structuredContent"]["report"]["result"] == overlay["result"],compute
        proc.stdin.close()
        assert proc.wait(15) == 0
    details["mcp"] = True
    if client:
        job = call("build.create",revision=rev,requestKey="build")
        ready = call("job.wait",job=job["id"],timeoutMs=65000)
        assert ready["state"]=="succeeded",ready
        assert call("build.verify",build=ready["build"])["verified"]>8
        call("export.web",build=ready["build"],path="dist/test",requestKey="export")
        dist = project/"dist/test"
        base = next(dist.rglob("world.json")).parent
        index = json.loads((base/"levels.json").read_text())
        assert index["scenes"]["vault"] == scenes["vault"]["folder"]
        for folder in index["scenes"].values():
            assert (base/folder/"scenery/foundation.mesh").is_file()
        record = temp/"recording.json"
        record.write_text(json.dumps(ledger))
        native = dict(env,TRACE=str(trace),CLIENT=str(base))
        proc = subprocess.run(["node",ROOT/"tests/trace.mjs",base,record],env=native,
                              text=True,capture_output=True,timeout=120)
        assert not proc.returncode,(proc.stdout[:500],proc.stderr[:1500])
        assert ledger["digest"] in proc.stdout,proc.stdout
        details["ledger"] = proc.stdout.strip()
        proc = subprocess.run(["node",ROOT/"tests/levels_client.mjs",base],env=native,
                              text=True,capture_output=True,timeout=30)
        assert not proc.returncode,(proc.stdout[:500],proc.stderr[:1500])
        details.update(json.loads(proc.stdout))
        if browser:
            proc = subprocess.run(["node",ROOT/"tests/levels_browser.mjs",dist],env=native,
                                  text=True,capture_output=True,timeout=180)
            assert not proc.returncode,(proc.stdout[-1500:],proc.stderr[-7000:])
            details["browser"] = json.loads(proc.stdout)
            replay = call("route.play",route=route,build=ready["build"],runner="browser",
                          requestKey="web-route")
            assert replay["verdict"] == "pass",json.dumps(replay)[:900]
            details["webRoute"] = True
            details["live"] = live(call,ready["build"])
            probe = call("view.diagnose",build=ready["build"],run=run,tick=5,
                         width=512,height=320,warmup=3,entity="gate",isolate=False,
                         passes=["color","ids"],overlays=[],requestKey="level-cut")
            assert probe["verdict"] == "pass",json.dumps(probe)[:1400]
            assert probe["frameStamp"]["tick"] == 5 and probe["summary"]["unchanged"]
            rows = call("view.records",table="labels",evidence=probe["evidence"],limit=96)["rows"]
            names = {row["entity"] for row in rows}
            assert {"hero","gate"} <= names and "key" not in names,names
            assert call("run.recording",run=run)["recording"] == ledger
            details["probe"] = {"tick":5,"visible":"gate","unchanged":True}
    return details


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/debug/engine")
    parser.add_argument("--client",type=Path,help="directory with player.js and player_bg.wasm")
    parser.add_argument("--trace",type=Path,default=ROOT/"target/debug/examples/trace")
    parser.add_argument("--browser",action="store_true",help="exercise streaming and restore with Chromium")
    args = parser.parse_args()
    if args.browser and not args.client:
        parser.error("--browser needs --client")
    with tempfile.TemporaryDirectory(dir=ROOT/"target",prefix="levels-") as folder:
        print(json.dumps(exercise(args.engine.resolve(),Path(folder),
                                  args.client.resolve() if args.client else None,
                                  args.trace.resolve(),args.browser),indent=2))
