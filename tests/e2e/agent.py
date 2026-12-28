"""Drive the shipped engine as a caller. Use --browser to include exported Wasm routes."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root/"scripts"))
from author import workplace  # noqa: E402
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
parser.add_argument("--out", type=Path)
parser.add_argument("--browser", action="store_true")
parser.add_argument("--socket", action="store_true")
flags = parser.parse_args()
engine = str(flags.engine.resolve())
link = []
evidence = []

def cli(op, args=None, session=None, expect=None):
    params = dict(args or {})
    if session:
        params["session"] = session
    proc = subprocess.run([engine, *link, op, json.dumps(params)], text=True,
                           cwd=root, env=env, capture_output=True, timeout=90)
    if proc.returncode and not expect:
        raise RuntimeError((op, proc.stdout[:950], proc.stderr[:400]))
    reply = json.loads(proc.stdout)
    if expect:
        assert proc.returncode and reply.get("code")==expect, reply
    return reply

@contextlib.contextmanager
def service():
    if not flags.socket:
        yield
        return
    windows = os.name=="nt"
    with tempfile.TemporaryDirectory(prefix="fb-",dir=None if windows else "/tmp") as sockets:
        # Windows serves a named pipe, which only its owner can open.
        address = "\\\\.\\pipe\\"+Path(sockets).name if windows else str(Path(sockets)/"engine.sock")
        ready = lambda: Path(address).name in os.listdir("\\\\.\\pipe\\") if windows else Path(address).exists()
        link.extend(["--socket",address])
        with subprocess.Popen([engine,"--root",str(out),"daemon",*link], env=env, cwd=root) as daemon:
            try:
                for _ in range(100):
                    if ready(): break
                    if daemon.poll() is not None: raise RuntimeError("daemon stopped")
                    time.sleep(.025)
                assert windows or Path(address).stat().st_mode & 0o777 == 0o600
                yield
            finally:
                daemon.terminate()
                daemon.wait(timeout=4)
                link.clear()

@contextlib.contextmanager
def mcp(*extra):
    with subprocess.Popen([engine, *link, "mcp", *extra],cwd=root,env=env,
                          text=True,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as proc:
        i = 0
        def send(method,params=None,notify=False):
            nonlocal i
            i += 1
            req={"jsonrpc":"2.0","method":method,"params":params or {}}
            if not notify:
                req["id"]=i
            print(json.dumps(req),file=proc.stdin,flush=True)
            if notify: return
            res=json.loads(proc.stdout.readline())
            assert res["id"]==i and "result" in res, res
            return res["result"]
        try:
            init=send("initialize",{"protocolVersion":"2025-11-25","capabilities":{},
                                    "clientInfo":{"name":"acceptance","version":"1"}})
            assert "tools" in init["capabilities"]
            send("notifications/initialized",notify=True)
            assert send("ping")=={}
            yield send
        finally:
            proc.stdin.close()
            proc.wait(timeout=5)

def tool(send, name, /, **args):
    res=send("tools/call",{"name":name,"arguments":args})
    assert not res.get("isError"), res
    answer=json.loads(res["content"][0]["text"])
    assert answer==res["structuredContent"],name
    return answer

def build(sid,rev,key):
    job=cli("build.create",{"revision":rev,"requestKey":key},sid)
    # The first build compresses the browser player on one thread. On a busy
    # computer that takes longer than one wait.
    until=time.monotonic()+400
    while True:
        result=cli("job.wait",{"job":job["id"],"timeoutMs":65000},sid)
        if result["state"] not in ("queued","running") or time.monotonic()>until:
            break
    assert result["state"]=="succeeded",result
    bid=result["build"]
    assert cli("build.verify",{"build":bid},sid)["verified"]>4
    return bid

def prove(sid,rev,label):
    bid=build(sid,rev,"build-"+label)
    checks=[]
    for route in ["cadence.smoke"]:
        for runner in ["native","browser"] if flags.browser else ["native"]:
            verdict=cli("route.play",{"route":route,"runner":runner,"build":bid,
                     "requestKey":f"{label}-{runner}-{route}"},sid)
            assert verdict["verdict"]=="pass",str(verdict)[:650]
            checks.append([route,runner,verdict["evidence"]])
    export=cli("export.web",{"build":bid,"path":"dist/"+label,"requestKey":"export-"+label},sid)
    assert (project/"dist"/label/"index.html").is_file() and export["build"]==bid
    evidence.append({"label":label,"revision":rev,"checks":checks,"build":bid})
    print(label,bid,len(checks),"passing routes",flush=True)

def scenario():
    create={"path":str(project),"template":"blank","requestKey":"new"}
    init=cli("project.create",create)
    assert cli("project.create",create)["revision"]==init["revision"]
    sid=None
    with mcp() as send:
        tools=send("tools/list")["tools"]
        assert len(tools)==8 and all("outputSchema" in t for t in tools)
        opened=tool(send,"session_open",project=str(project),branch="main",requestKey="author")
        sid=opened["session"]
        assert cli("session.attach",session=sid)["revision"]==opened["revision"]
        inspect=tool(send,"call",session=sid,name="project.inspect",args={})
        assert inspect==cli("project.inspect",session=sid)
        assert inspect["entities"]>=1
        code='@deterministic\npub fn run(_s: str, _i: str) -> Result<str, str> {\n    .Ok(r#"{"calls":[{"op":"scene.query","args":{"component":"Camera","fields":["name"]}}],"return":["$last.rows.0.id"]}"#)\n}\n'
        first=tool(send,"script_run",session=sid,source=code,requestKey="query")
        assert first["result"]==["camera"],first
        assert cli("script.run",{"source":code,"requestKey":"query"},sid)==first
        bad=send("tools/call",{"name":"call","arguments":{"name":"project.inspect","args":{}}})
        assert bad["isError"] and "structuredContent" not in bad
    with mcp("--tools","fab,kit","--no-output-schema") as send:
        tools=send("tools/list")["tools"]
        names={t["name"] for t in tools}
        assert {"fab_search","fab_inspect","fab_import","kit_apply"}<=names
        assert "fab_accept" not in names and not any("outputSchema" in t for t in tools)
        assert sid in json.dumps(tool(send,"session_list"))
        head=tool(send,"session_attach",session=sid)["revision"]
        assert head==init["revision"]
        kit=lambda name:json.loads((root/"kits/cadence"/(name+".json")).read_text())
        dep=tool(send,"kit_apply",session=sid,manifest=kit("rhythm"),base=head,requestKey="install-rhythm")
        v1=tool(send,"kit_apply",session=sid,manifest=kit("1.0.0"),base=dep["revision"],requestKey="install")
        assert cli("kit.describe",{"id":"cadence"},sid)["kit"]["version"]=="1.0.0"
        ops=cli("kit.generate",{"id":"cadence","generator":"line","params":{"count":3,"space":1.5}},sid)["ops"]
        args={"ops":ops,"base":v1["revision"],"requestKey":"apply"}
        edit=cli("scene.patch",args,sid)
        assert cli("scene.patch",{**args,"ops":[dict(reversed(list(op.items()))) for op in ops]},sid)==edit
        cli("scene.patch",{**args,"requestKey":"stale"},sid,expect="revision_conflict")
        prove(sid,edit["revision"],"cadence1")
        upgrade=tool(send,"kit_apply",session=sid,manifest=kit("2.0.0"),base=edit["revision"],requestKey="upgrade")
        assert upgrade["details"]["migrated"]>=1,upgrade
        def clock():
            return cli("scene.query",{"component":"Driver"},sid)["rows"][0]["components"]["Driver"]["components"]["cadence.Clock"]
        assert clock()=={"elapsed":0},clock()
        prove(sid,upgrade["revision"],"cadence2")
        undo=cli("revision.revert",{"base":upgrade["revision"],"revision":upgrade["revision"],
                  "requestKey":"rollback"},sid)
        assert clock()=={"ticks":0},clock()
        assert cli("kit.describe",{"id":"cadence"},sid)["kit"]["version"]=="1.0.0"
        prove(sid,undo["revision"],"rollback")
        cli("session.close",{"requestKey":"close"},sid)
    with mcp("--direct") as send:
        tools=send("tools/list")["tools"]
        assert len(tools)>90 and len(tools)==len({t["name"] for t in tools})
        assert sid not in json.dumps(tool(send,"session_list"))
    path=out/"report.json"
    path.write_text(json.dumps({"checks":evidence,"socket":flags.socket,"browser":flags.browser},indent=2)+"\n")
    print("PASS CLI and MCP, script retry, session reconnect, switch capabilities, migration, export and rollback",path)
if __name__=="__main__":
    with workplace(flags.out, "agent-") as out:
        env = {**os.environ, "ENGINE_STATE":str(out/"state")}
        project = out/"blank"
        with service():
            scenario()
