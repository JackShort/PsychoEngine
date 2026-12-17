"""Exercise NPC evidence through public tools and compare a sealed Wasm player."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def exercise(binary, temp, client, trace):
    project = temp/"watch"
    env = dict(os.environ, ENGINE_STATE=str(temp/"sessions"))
    env.pop("ENGINE_SOCKET", None)
    if client:
        home = temp/"engine"
        (home/"target").mkdir(parents=True)
        (home/"web").symlink_to(ROOT/"web", target_is_directory=True)
        (home/"target"/"client").symlink_to(client, target_is_directory=True)
        env["ENGINE_HOME"] = str(home)
    session = None

    def call(op, **args):
        if session:
            args["session"] = session
        proc = subprocess.run([binary, op, json.dumps(args)], text=True,
                              capture_output=True, env=env, timeout=120)
        assert not proc.returncode, (op, proc.stdout[:1200], proc.stderr[:500])
        return json.loads(proc.stdout)

    call("project.create", template="blank", path=str(project), requestKey="new")
    session = call("session.open", project=str(project), requestKey="open")["session"]
    doc = (ROOT/"docs/npc.md").read_text()
    ops = json.loads(doc.split("```json\n")[1].split("```")[0])
    code = doc.split("```js\n")[1].split("```")[0]
    ops.append({"op":"script.set","id":"game","source":code})
    # Include an independent terrain-conforming surface, instances and a
    # fitted hull in the same portable simulation.
    ops.extend([
        {"op":"geometry.layer","id":"hill","input":{
            "type":"brush","value":{"center":[12,0],"radius":2.5,"add":0.6}}},
        {"op":"geometry.generate","id":"path","recipe":{
            "sweep":{"curve":{"points":[[11,0.2,2],[12,0.2,0],[11,0.2,-2]],"conform":True},
                     "segments":16,"lods":[8]},"collision":True,"collisionLod":1}},
        {"op":"geometry.instance","id":"stones","recipe":{
            "scatter":{"state":{"seed":18},"bounds":[-24,-20,-16,-15],"count":8,"spacing":1},
            "visual":{"kind":"box","size":[0.4,1,0.4]}}}
    ])
    revision = call("script.run", requestKey="author", input=ops, source="""
        const scene = await call("scene.patch",{base:ctx.revision,ops:ctx.input,requestKey:"scene"})
        const recipe = {visual:{kind:"box",size:[1,2,1],translation:[8,1,4]},settings:{kind:"hull"}}
        const fit = await call("geometry.fit",{base:scene.revision,id:"solid",recipe,requestKey:"fit"})
        return fit.revision
    """)["result"]
    assert call("project.validate")["verdict"] == "pass"
    run = call("run.start", revision=revision, seat=0, requestKey="start")["run"]

    def inspect(handle):
        return call("play.actors", run=handle, id="watcher", fields=["npc"])["rows"][0]["npc"]

    def step(start, n, name):
        return call("run.step",run=run,expectedTick=start,ticks=n,requestKey=name)

    step(0,1,"first")
    first = inspect(run)
    assert first["visible"][0]["distance"] == 4 and first["facts"]["lastSeen"]["expires"] == 4
    step(1,1,"hide")
    hidden = inspect(run)
    assert hidden["probes"][0]["status"] == "hidden" and hidden["pendingSounds"] == 1
    snapshot = call("run.snapshot",run=run,expectedTick=2,requestKey="save")["snapshot"]
    step(2,1,"hear")
    event = inspect(run)["heard"][0]
    assert event["tick"] == 2 and event["obstructed"] and event["blocker"] == "stone"
    assert 0.12 < event["intensity"] < 0.14
    result = step(3,1,"expire")
    final = inspect(run)
    actions = [t["selected"] for t in final["traces"]]
    assert actions == ["follow","recall","investigate","rest"]
    assert not final["facts"] and final["probes"][0]["status"] == "occluded"
    assert final["traces"][2]["observed"]["heard"][0] == event
    assert call("play.inspect",run=run)["state"]["selected"] == "rest"
    call("run.restore",run=run,expectedTick=4,snapshot=snapshot,requestKey="restore")
    assert inspect(run) == hidden
    assert step(2,2,"repeat")["digest"] == result["digest"]
    assert inspect(run) == final
    ledger = call("run.recording",run=run)["recording"]
    replay = call("run.start",recording=ledger,revision=revision,requestKey="replay")["run"]
    assert inspect(replay) == final
    report = call("script.run",requestKey="read",input=run,source="""
      const view = await call("play.actors",{run:ctx.input,id:"watcher",fields:["npc"]})
      return view.rows[0].npc.traces.map(t=>t.selected)
    """)["result"]
    assert report == actions
    with subprocess.Popen([binary,"mcp","--tools","play"],env=env,text=True,
                          stdin=subprocess.PIPE,stdout=subprocess.PIPE) as proc:
        def rpc(method,params,index=None):
            message = dict(jsonrpc="2.0",method=method,params=params)
            if index is not None:
                message["id"] = index
            print(json.dumps(message),file=proc.stdin,flush=True)
            if index is not None:
                return json.loads(proc.stdout.readline())["result"]
        rpc("initialize",{"protocolVersion":"2025-11-25","capabilities":{},
                          "clientInfo":{"name":"npc","version":"1"}},1)
        rpc("notifications/initialized",{})
        read = rpc("tools/call",{"name":"play_actors","arguments":{
            "session":session,"run":run,"id":"watcher","fields":["npc"]}},2)
        assert read["structuredContent"]["rows"][0]["npc"] == final
        proc.stdin.close()
        assert proc.wait(15) == 0
    details = dict(actions=actions,blocker=event["blocker"],intensity=event["intensity"],
                   snapshot=True,replay=True,cli=True,psychoscript=True,mcp=True)


    if client:
        step(4,96,"longer")
        ledger = call("run.recording",run=run)
        job = call("build.create",revision=revision,requestKey="build")
        ready = call("job.wait",job=job["id"],timeoutMs=65000)
        assert ready["state"]=="succeeded", ready
        assert call("build.verify",build=ready["build"])["verified"]>4
        call("export.web",build=ready["build"],path="dist/test",requestKey="export")
        base = next((project/"dist/test").rglob("world.json")).parent
        record = temp/"recording.json"
        record.write_text(json.dumps(ledger))
        native = dict(env,TRACE=str(trace),CLIENT=str(base))
        proc = subprocess.run(["node",ROOT/"tests/trace.mjs",base,record],env=native,
                              text=True,capture_output=True,timeout=120)
        assert not proc.returncode,(proc.stdout[:500],proc.stderr[:1500])
        assert ledger["recording"]["digest"] in proc.stdout,proc.stdout
        details["ledger"] = proc.stdout.strip()
    return details


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/debug/engine")
    parser.add_argument("--client",type=Path)
    parser.add_argument("--trace",type=Path,default=ROOT/"target/debug/examples/trace")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT/"target",prefix="npc-") as folder:
        print(json.dumps(exercise(args.engine.resolve(),Path(folder),
                                  args.client.resolve() if args.client else None,
                                  args.trace.resolve()),indent=2))

