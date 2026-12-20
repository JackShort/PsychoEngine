"""Exercise installed PsychoEngine without any development tools on its PATH.

Python drives a black-box test. Run prepare once and browser on the same
directory with a verified managed browser cache. All output stays local.
"""
from contextlib import contextmanager
from pathlib import Path
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
SYSTEM = "/usr/bin:/bin:/usr/sbin:/sbin"

def write(file, value):
    file.write_text(json.dumps(value,indent=2)+"\n")

def source_registry(root):
    """Project the retained release index onto the exact local package versions."""
    raw = (root / "index.json").read_bytes()
    index = json.loads(raw)
    assert index["schema"] == 1
    def canonical(data):
        return (json.dumps(data, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode()
    assert canonical(index) == raw, "Noncanonical release index"
    releases = {(r["id"], r["version"]): r for r in index["packages"]}
    assert len(releases) == len(index["packages"]), "Duplicate package release"
    assert list(releases) == sorted(releases), "Unexpected release order"
    expected = {}
    for manifest in sorted((root / "plugins").glob("*/plugin.json")):
        package = json.loads(manifest.read_bytes())
        name = manifest.parent.name
        assert package["id"] == name, "Mismatched source package"
        key = name, package["version"]
        assert key in releases, f"Unindexed source package {key}"
        expected[name] = releases[key]
    assert expected, "Empty source registry"
    active = canonical({"schema": 1, "packages": [expected[k] for k in sorted(expected)]})
    return expected, hashlib.sha256(active).hexdigest(), {
        "count": len(releases), "sha256": hashlib.sha256(raw).hexdigest()}

def run(args, cwd, env, denied=False):
    p = subprocess.run(args, cwd=cwd, env=env, text=True, capture_output=True, timeout=210)
    if bool(p.returncode) != denied:
        raise RuntimeError(f"{args[:2]} returned {p.returncode} {p.stdout[:940]} {p.stderr[:650]}")
    return p.stdout + (p.stderr if denied else "")

@contextmanager
def mcp(exe, cwd, env):
    with subprocess.Popen([exe,"mcp","--direct"],cwd=cwd,env=env,text=True,
                          stdin=subprocess.PIPE,stdout=subprocess.PIPE) as proc:
        seq = 0
        observed = dict(changes=0)
        def send(method, params=None, notify=False):
            nonlocal seq
            seq += 1
            req = dict(jsonrpc="2.0",method=method,params=params or {})
            if not notify:
                req["id"] = seq
            print(json.dumps(req),file=proc.stdin,flush=True)
            if notify:
                return
            reply = json.loads(proc.stdout.readline())
            while reply.get('method')=='notifications/tools/list_changed' and 'id' not in reply:
                observed['changes'] += 1
                reply = json.loads(proc.stdout.readline())
            assert reply["id"] == seq and "result" in reply, reply
            return reply["result"]
        def tool(name, **fields):
            result = send("tools/call",dict(name=name,arguments=fields))
            if result.get("isError"):
                raise RuntimeError((name,str(result)[:720]))
            value = result["structuredContent"]
            assert json.loads(result["content"][0]["text"]) == value
            return value
        try:
            info = send("initialize",dict(protocolVersion="2025-11-25",capabilities={},
                        clientInfo=dict(name="installed-game",version="1")))
            assert info["serverInfo"]["name"] == "psychoengine"
            send("notifications/initialized",notify=True)
            tools = {t["name"] for t in send("tools/list")["tools"]}
            assert {"session_open","script_run","project_create","build_create","export_web"} <= tools
            observed.update(server=info["serverInfo"],tools=len(tools))
            yield tool, observed, lambda: {t["name"] for t in send("tools/list")["tools"]}
            assert send("ping") == {}
        finally:
            proc.stdin.close()
            assert proc.wait(timeout=14) == 0

AUTHOR = """
const phase = await call("plugin.run",{id:"phase",args:[30],tick:65})
if(phase.report.result.value!==5) throw Error("phase failed")
const change = await studio().scene.update([
  {op:"game.set",field:"play.controls",value:{move:true}},
  {op:"game.set",field:"play.sdk",value:{version:1}},
  {op:"terrain.configure",value:{form:"flat",water:"dry",elevation:-12}},
  {op:"set",entity:"camera",component:"Transform",field:"translation",value:[0,1.8,5]},
  {op:"set",entity:"camera",component:"Camera",field:"target",value:[0,1,0]},
  {op:"create",id:"seed",at:[0,1,0],components:{
    Body:{kind:"kinematic",shape:{type:"capsule",radius:.59,halfHeight:.41}},Visual:{
    kind:"capsule",size:[1.18,2,1.18],segments:32,color:"#eb6825",roughness:.34}}},
  {op:"create",id:"pedestal",at:[0,-.08,0],components:{Visual:{
    kind:"cylinder",size:[4,.16,4],segments:32,color:"#243b50",bevel:.04}}},
  {op:"script.set",id:"game",source:ctx.input.game}
])
return {phase:phase.report.result.value,revision:change.revision}
"""
GAME = """
function step(f) {
  const s=f.state, ocean=f.extension("ocean").methods
  if(f.tick===1) ocean.configure("sea",{
    level:-.14,wind:[-3,2],weather:0,fetch:12000,current:[-.32,.1],
    swellA:[1,0,.11,12],swellB:[0,1,.055,8],seed:11,sources:511,foamLife:1
  })
  if(f.results.sea && !f.results.sea.accepted) throw Error("Ocean configuration failed")
  if(f.tick>=2) {
    const probe=f.scene({type:"water",point:[0,0,0]})
    s.wave=probe.height
    s.sea=probe.id
  }
  s.travel=(s.travel||0)+(f.input.moveY||0)
  if (f.tick===2) s.phase=f.plugins.clock.value
  const x=Math.min(1,s.travel*.025)
  return {state:s,actors:{seed:{translation:[x,1,0]}},
    plugins:{clock:{plugin:"phase",args:[30]}}}
}
return {step}
"""
class Trial:
    def __init__(self, args):
        self.out = args.out.resolve()
        self.home = self.out/"empty home"
        self.prefix = self.home/".local/share/psychoengine"
        self.project = self.out/"capsule"
        self.exe = self.prefix/"bin/pe"
        self.source = args.source.resolve()
        self.version = (self.source/"latest").read_text().strip().lstrip("v")
        self.previous = args.previous
        self.sh = self.source/("v"+self.version)/"install.sh"
        self.env = {k:os.environ[k] for k in ["TMPDIR","XDG_RUNTIME_DIR"] if k in os.environ}
        self.env.update(HOME=str(self.home),USERPROFILE=str(self.home),SHELL="/bin/zsh",
                        PATH=str(self.exe.parent),HEADLESS="1",PSYCHOENGINE_RELEASE_DIR=str(self.source),
                        PSYCHOENGINE_BROWSER_OFFLINE="1",PSYCHOENGINE_BROWSER_CACHE=str(args.cache.resolve()))
        self.sysenv = dict(self.env, PATH=SYSTEM)
        self.sid = None
    def pe(self, *args, cwd=None, denied=False, system=False, **env):
        data = run([self.exe,*args],cwd or self.out,dict(self.sysenv if system else self.env,**env),denied)
        return data if denied else json.loads(data)
    def call(self, op, **fields):
        if self.sid:
            fields["session"] = self.sid
        return self.pe(op,json.dumps(fields,separators=(",",":")))
    def prepare(self):
        self.home.mkdir(parents=True)
        run(["/bin/sh",self.sh],self.home,self.sysenv)
        profile = (self.home/".zshrc").read_text()
        assert profile.count(str(self.exe.parent)) == 1
        assert self.pe("version")["version"] == self.version
        doctor = self.pe("doctor")
        assert doctor["inventory"]["verified"] and doctor["mode"]=="distribution" and doctor["ready"]
        assert self.pe("skill")["name"] == "psychoengine"
        assert self.pe("api")["schema"] == doctor["schema"]
        assert self.pe("browser","verify")["verified"]
        assert "previous" in self.pe("rollback",denied=True)
        report = dict(version=self.version,inventory=doctor["inventory"],schema=doctor["schema"])
        with mcp(self.exe,self.out,self.env) as (tool, info, refresh):
            report["mcp"] = info
            tool("project_create",path=str(self.project),template="blank",id="capsule",requestKey="game")
            opened = tool("session_open",project=str(self.project),branch="main",requestKey="open",
                          capabilities=["read","stage","commit","execute","acquire"])
            self.sid = opened["session"]
            # Resolve the exact source registry in the product, including its mixed
            # sources directory. No Rust, Python, Git or external build scripts on PATH.
            expected, active_digest, report["retainedIndex"] = source_registry(ROOT)
            registry = self.call("registry.add",id="official",source=str(ROOT),layout="sources",
                                 requestKey="import-catalog")
            assert registry["digest"] == active_digest, (registry["digest"], active_digest)
            assert registry["releases"] == len(expected)
            report["registry"] = dict(count=registry["releases"],sha256=registry["digest"])
            base = opened["revision"]
            reviewed = json.loads((ROOT/"permissions.json").read_bytes())
            for name in ("phase","ocean"):
                pin = expected[name]
                query = self.call("plugin.package.search",query=name,registry="official")
                assert any(r["id"]==name and r["sha256"]==pin["sha256"] for r in query["rows"])
                applied = self.call("plugin.package.install",id=name,version=pin["version"],
                                    registry="official",base=base,sha256=pin["sha256"],
                                    allow={name:reviewed[name]},requestKey="install-"+name)
                base = applied["revision"]
                assert applied["details"]["lock"][name]["sha256"] == pin["sha256"]
            report["plugins"] = applied["details"]["lock"]
            example = (ROOT/"plugins/ocean/examples/use.psy").read_text()
            wave = tool("script_run",source=example,session=self.sid,requestKey="sample-wave")["result"]
            assert wave["wet"] and wave["normal"][1] > 0
            report["ocean"] = wave
            after = refresh()
            methods = self.call("plugin.tools",id="ocean")["rows"]
            assert info["changes"] > 0 and methods and all(m["mcp"] in after for m in methods)
            info["installedTools"] = len(after)
            result = tool("script_run",source=AUTHOR,input={"game":GAME},session=self.sid,
                          requestKey="compose")["result"]
            assert result["phase"] == 5
            rev = result["revision"]
            started = self.call("run.start",revision=rev,requestKey="start")["run"]
            advanced = self.call("run.step",run=started,expectedTick=0,ticks=4,requestKey="advance")
            assert advanced["tick"] == 4 and not advanced["error"], advanced.get("error")
            snapshot = self.call("play.inspect",run=started)["state"]
            assert snapshot["phase"] == 1 and snapshot["travel"] == 0, snapshot
            assert snapshot["sea"] == "ocean" and abs(snapshot["wave"]) < 1, snapshot
            report.update(state=snapshot,revision=rev,session=self.sid)
            self.call("workspace.sync",base=rev,requestKey="sync")
            job = tool("build_create",session=self.sid,revision=rev,requestKey="seal")
            while job["state"] in ("queued","running","interrupted"):
                job = self.call("job.wait",job=job["id"],timeoutMs=90000)
            assert job["state"] == "succeeded", job
            bid = job["build"]
            self.call("build.verify",build=bid)
            tool("export_web",session=self.sid,path="dist/capsule",build=bid,requestKey="export")
            folder = self.project/"dist/capsule"
            manifest = json.loads((folder/"manifest.json").read_bytes())
            assert manifest["build"] == bid
            license_name = "THIRD-PARTY-NOTICES.txt"
            license_item = manifest["files"][license_name]
            license_text = (folder/license_item["path"]).read_bytes()
            assert license_item["startup"] is False
            assert license_item["sha256"] == hashlib.sha256(license_text).hexdigest()
            assert license_text == (ROOT/"web"/license_name).read_bytes()
            assert (ROOT/"LICENSE").read_bytes() in license_text
            assert f'href="{license_item["path"]}"' in (folder/"index.html").read_text()
            report["browserLicenseSha256"] = license_item["sha256"]
            for f in folder.rglob("*.mjs"):
                assert f.name not in {"harness.mjs","host.mjs","preview.mjs"}
                assert "listenLocal" not in f.read_text()
            report.update(build=bid,player=manifest["files"]["player_bg.wasm"]["sha256"])
            if self.previous:
                self.cycle(tool,report)
            assert self.pe("versions")["active"]==self.version
            assert (self.home/".zshrc").read_text() == profile
        write(self.out/"prepared.json", report)
        print("Installed MCP, package, script, simulation and export passed",bid)
    def selection_checks(self):
        # The project and the running desktop use different engine versions.
        # Observe the version through actual stdio server greetings.
        request = self.out/"selector request.json"
        init = json.dumps(dict(jsonrpc="2.0",id=1,method="initialize",
                    params=dict(protocolVersion="2025-11-25",capabilities={},
                                clientInfo=dict(name="selector",version="1"))))+"\n"
        def invoke(*args, data="", **env):
            result = subprocess.run([self.exe,*args],cwd=self.out,env=dict(self.env,**env),
                                    input=data,text=True,capture_output=True,timeout=30)
            if result.returncode:
                raise RuntimeError(result.stdout[:480]+result.stderr[:240])
            return json.loads(result.stdout)
        def version(*args):
            hello = invoke("mcp",*args,data=init,PSYCHOENGINE_VERSION=self.previous)
            return hello["result"]["serverInfo"]["version"]
        observed = {}
        for name in ("flag","positional","inline","file","equals","stdin","args-stdin","pretty","prefix"):
            key = "selector-"+name
            payload = json.dumps(dict(project=str(self.project),requestKey=key))
            request.write_text(payload)
            argv, data = {
                "flag": (["--project",self.project,"--key",key],""),
                "positional": ([self.project,"--key",key],""),
                "inline": ([payload],""),
                "file": (["--args",request],""),
                "equals": (["--args="+str(request)],""),
                "stdin": (["-"],payload),
                "args-stdin": (["--args","-"],payload),
                "pretty": ([self.project,"--key",key],""),
                "prefix": (["--key",key,self.project],""),
            }[name]
            command = ["--pretty","session.open"] if name=="pretty" else ["session.open"]
            sid = invoke(*command,*argv,data=data)["session"]
            try:
                observed[name] = version("--session",sid)
                if name=="flag":
                    request.write_text(json.dumps(dict(session=sid)))
                    observed["mcp-file"] = version("--args",request)
                    observed["mcp-equals"] = version("--args="+str(request))
                    # Exercise a larger JSON packet and raw script stdin independently.
                    text = "x"*98304
                    packet = dict(session=sid,source="return ctx.input.length",input=text,requestKey="json")
                    assert invoke("script.run","--args","-",data=json.dumps(packet))["result"]==len(text)
                    assert invoke("script.run","-","--session",sid,"--key","raw",data="return 6*7")["result"]==42
            finally:
                self.pe("--session",sid,"session.close","--key","close-"+name)
        assert set(observed.values())=={self.version},observed
        assert self.pe("versions")["active"]==self.previous
        return observed

    def dispatcher(self, selected, runtime, cwd=None):
        view = self.pe("doctor", cwd=cwd)["dispatcher"]
        assert view["version"] == selected and view["runtime"] == runtime
        assert view["bootstrapVersion"] == self.version and view["bootstrapMatchesReceipt"]
        first = self.prefix/"versions"/self.version/"bin/pe"
        active = self.prefix/"versions"/selected/"bin/pe"
        assert view["bootstrapSha256"] == hashlib.sha256(first.read_bytes()).hexdigest()
        assert view["sha256"] == hashlib.sha256(active.read_bytes()).hexdigest()
        return view

    def cycle(self, tool, report):
        selectors = [self.dispatcher(self.version, self.version)]
        assert self.pe("pin",self.version,cwd=self.project)["pin"]==self.version
        old = self.pe("install",self.previous)
        assert old["active"] == self.previous and old["previous"] == self.version
        assert self.pe("version")["version"]==self.previous
        assert self.pe("version",cwd=self.project)["version"]==self.version
        selectors += [self.dispatcher(self.previous, self.previous),
                      self.dispatcher(self.previous, self.version, cwd=self.project)]
        assert self.pe("--session",self.sid,"session.attach",PSYCHOENGINE_VERSION="0.0.6")["revision"]==report["revision"]
        assert tool("session_attach",session=self.sid)["revision"]==report["revision"]
        report["selectors"] = self.selection_checks()
        assert self.pe("unpin",cwd=self.project)["pin"] is None
        assert self.pe("version",cwd=self.project)["version"]==self.previous
        now = self.pe("update")
        assert now["active"] == self.version and now["previous"] == self.previous
        selectors.append(self.dispatcher(self.version, self.version))
        assert self.pe("rollback") == old
        selectors.append(self.dispatcher(self.previous, self.previous))
        assert self.call("session.attach")["revision"] == report["revision"]
        assert self.pe("rollback") == now
        selectors.append(self.dispatcher(self.version, self.version))
        assert selectors[0] == selectors[3] == selectors[5] and selectors[1] == selectors[4]
        assert selectors[0]["sha256"] != selectors[1]["sha256"]
        report["dispatchers"] = selectors
        # Damage only the disposable installed copy, leaving both signed
        # releases unchanged. Recovery must skip the failed dispatcher.
        record = self.prefix/"versions"/self.version/"DISPATCHER"
        prior = record.read_bytes()
        try:
            record.write_bytes(prior + b"invalid\n")
            assert "dispatcher" in self.pe("version",denied=True).lower()
            recovery = self.pe("rollback")
            assert recovery["active"] == self.previous
            assert recovery["recovered"]["version"] == self.version
            report["dispatcherRecovery"] = recovery["recovered"]
        finally:
            record.write_bytes(prior)
        assert self.pe("rollback") == now
        assert tool("session_attach",session=self.sid)["revision"] == report["revision"]
        report["versions"] = [old,now,old,now]
        # Every rejection leaves the verified installation and the active pointer intact.
        denied = []
        def refusal(name, argv, text, **changes):
            prior = (self.prefix/"active").read_bytes()
            reply = run(argv,self.out,dict(self.sysenv,**changes),True)
            assert text.lower() in reply.lower(), reply[:480]
            assert prior == (self.prefix/"active").read_bytes()
            denied.append(name)
        refusal("absent pin",[self.exe,"version"],"unavailable",PSYCHOENGINE_VERSION="0.0.6")
        refusal("invalid selector",[self.exe,"install","../bad"],"version")
        fake = self.out/"corrupt"
        folder = fake/("v"+self.version)
        folder.mkdir(parents=True)
        archive = next((self.source/folder.name).glob("*-macos-arm64.tar.gz"))
        for name in ("SHA256SUMS","SHA256SUMS.sig",archive.name):
            shutil.copyfile(archive.parent/name,folder/name)
        for name, text in (("SHA256SUMS.sig","signature"),("SHA256SUMS","signature"),(archive.name,"checksum")):
            with (folder/name).open("r+b") as f:
                b = f.read(1)
                f.seek(0)
                f.write(bytes([b[0]^1]))
            refusal(name,[self.exe,"install",self.version],text,PSYCHOENGINE_RELEASE_DIR=str(fake))
            shutil.copyfile(archive.parent/name,folder/name)
        stale = self.prefix/"versions"/self.previous/"docs/psychoscript.d.ts"
        original = stale.read_bytes()
        try:
            stale.write_bytes(original+b"\n")
            refusal("damaged rollback",[self.exe,"rollback"],"incorrect size")
        finally:
            stale.write_bytes(original)
        report["rejected"] = denied

    def browser(self):
        prep = json.loads((self.out/"prepared.json").read_bytes())
        self.sid = prep["session"]
        assert self.pe("version")["version"] == prep["version"]
        components = self.pe("browser","status")["components"]
        assert all(item["source"]=="managed" and item["ready"] for item in components.values())
        token = str(uuid.uuid4())
        def observe(name, **params):
            return self.call("runtime."+name,**params)
        def change(name, **params):
            return observe(name, requestKey=token+"-"+name+"-"+str(uuid.uuid4()),**params)
        session = change("open",build=prep["build"],controls=True,width=800,height=480)
        instance = session["instance"]
        try:
            read = change("attach",instance=instance)["attachment"]
            control = change("attach",instance=instance,access="control")["attachment"]
            before = observe("query",attachment=read,parts=["renderer","gameplay","passes"])
            assert before["stamp"]["gpuFrame"]>0
            change("input",attachment=control,actions=[
                dict(type="press",key="Enter"),dict(type="wait",ms=300),
                dict(type="down",key="w"),dict(type="wait",ms=500)])
            captured = change("capture",attachment=read,entity="seed",hdrPoints=[[.5,.5]])
            stamp = captured["stamp"]
            state = captured["gameplay"]["state"]
            write(self.out/"capture.json",captured)
            assert state["sea"]=="ocean" and state["wave"] != prep["state"]["wave"]
            assert stamp["tick"] == captured["gameplay"]["tick"] > 1
            assert stamp["gpuFrame"] == captured["renderer"]["frame"] == captured["passes"]["graph"]["frame"]
            assert captured["artifact"]["kind"]=="image/png" and captured["input"]["held"]["moveY"]==1
            assert state["phase"] == 1 and state["travel"] > 0, state
            change("input",attachment=control,actions=[dict(type="up",key="w")])
            change("detach",attachment=control)
            change("detach",attachment=read)
            # Switch the global selection without stopping this running game.
            if self.previous:
                assert self.pe("rollback")["active"] == self.previous
                assert self.pe("version")["version"] == self.previous
            try:
                time.sleep(.25)
                again = change("attach",instance=instance)
                view = observe("query",attachment=again["attachment"],parts=["gameplay","renderer","passes"])
                assert again["build"]==prep["build"] and view["instance"]==instance
                assert view["stamp"]["tick"]>stamp["tick"] and view["stamp"]["frame"]>stamp["frame"]
                assert view["gameplay"]["state"]["travel"] >= state["travel"]
            finally:
                if self.previous:
                    assert self.pe("rollback")["active"] == self.version
        finally:
            change("close",instance=instance)
        assert not any(i["instance"]==instance for i in observe("list")["instances"])
        def path(key):
            return components[key]["path"]
        standalone = run([path("node"),ROOT/"tests/plugins/standalone.mjs",self.project/"dist/capsule"],
                         self.out,dict(self.env,PSYCHOENGINE_PLAYWRIGHT=path("playwright"),CHROMIUM=path("chromium")))
        assert prep["build"] in standalone
        report = dict(build=prep["build"],instance=instance,state=state,before=before["stamp"],
                      frame=stamp,reconnected=view["stamp"],standalone=standalone.strip(),
                      image=captured["artifact"]["id"],passes=captured["passes"]["names"])
        write(self.out/"browser.json",report)
        print("WebGPU, input, installation switch, session reconnect and standalone passed",report["build"])

if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("phase",choices=["prepare","browser"])
    for key in ("source","cache","out"):
        cli.add_argument(key,type=Path)
    cli.add_argument("--previous")
    args = cli.parse_args()
    getattr(Trial(args),args.phase)()
