"""Offline package workflow using only the public CLI and MCP, including independent registries."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import base64
import hashlib
import json
import os
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
REGISTRY = Path(os.environ.get("OUTER_REGISTRY_ROOT", ROOT)).resolve()
KIND = "plugin.package."
ZERO = "0" * 40


def digest(path):
    m = hashlib.sha256()
    with path.open("rb") as f:
        for part in iter(lambda: f.read(1024 * 1024), b""):
            m.update(part)
    return m.hexdigest()


class CLI:
    def __init__(self, engine, folder):
        self.engine = engine.resolve()
        self.state = folder / "state"
        self.env = {k: v for k, v in os.environ.items() if k != "ENGINE_SOCKET"}
        self.env.update(ENGINE_HOME=str(ROOT), ENGINE_STATE=str(self.state))
        self.session = None
        self.sequence = 0
        self.refusals = []
        self.examples = "examples" in self.invoke(["describe","plugin.package.test"])["inputSchema"]["properties"]

    def invoke(self, argv, body=None, error=None):
        proc = subprocess.run([self.engine, *argv], input=body, env=self.env, text=True, cwd=ROOT,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=120)
        assert proc.stdout, (argv, proc.stderr[:400])
        response = json.loads(proc.stdout)
        if error is not None:
            assert proc.returncode and response["ok"] is False and error.lower() in json.dumps(response).lower(), (argv, error, response)
            self.refusals.append(error)
        else:
            assert proc.returncode == 0, (argv, response)
        return response

    def __call__(self, op, write=False, error=None, shared=False, **arguments):
        self.sequence += 1
        if write:
            arguments.setdefault("requestKey", "package-action-" + str(self.sequence))
        if self.session and not shared:
            arguments["session"] = self.session
        return self.invoke([op, "--args", "-"], json.dumps(arguments), error)

    def open(self, path):
        self.session = None
        self("project.create", True, path=str(path), template="blank", id="separate")
        opened = self("session.open", True, project=str(path), branch="main",
                      capabilities=["read","stage","commit","execute","acquire"])
        self.session = opened["session"]
        return opened["revision"]

    def current(self):
        return self("session.attach")["revision"]


def mcp(c):
    requests = [
        ("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "package-conformance", "version":"1"}}),
        ("notifications/initialized", {}), ("tools/list", {}),
        ("tools/call", {"name": "plugin_package_list", "arguments": {"session": c.session}}),
        ("tools/call", {"name": "call", "arguments": {"name": "registry.list", "args": {}}}),
        ("tools/call", {"name": "plugin_package_test", "arguments": {"session": c.session, "id": "rhythm"}}),
    ]
    lines = []
    for i, (method, params) in enumerate(requests):
        frame = {"jsonrpc":"2.0", "method":method, "params":params}
        if i != 1:
            frame["id"] = i
        lines.append(json.dumps(frame))
    result = subprocess.run([c.engine, "mcp", "--tools", "plugin,registry"], text=True, capture_output=True,
                            check=True, timeout=60, input="\n".join(lines) + "\n", env=c.env, cwd=ROOT)
    out = {line["id"]:line["result"] for line in map(json.loads, result.stdout.splitlines()) if "id" in line}
    tools = sorted(t["name"] for t in out[2]["tools"] if t["name"].startswith(("plugin_package_", "registry_")))
    assert {"plugin_package_install","registry_add","plugin_package_test","plugin_package_rollback"} <= set(tools)
    assert set(out[3]["structuredContent"]["lock"]) == {"phase","rhythm"}
    assert out[4]["structuredContent"]["count"] > 0
    assert out[5]["structuredContent"]["ok"] is True
    return tools


def shell_json(cmd, **options):
    proc = subprocess.run(cmd, cwd=ROOT, text=True, capture_output=True, timeout=180, **options)
    assert not proc.returncode, (cmd,proc.stdout[:400],proc.stderr[:1400])
    return json.loads(proc.stdout)


def repository_check(c, folder, signature):
    dist = folder / "release"
    args = [sys.executable, "-B", REGISTRY / "tools/catalog.py", "--engine", c.engine,
            "--engine-sha256", signature, "--check"]
    result = shell_json(args + ["--output",dist,"--base-index",REGISTRY / "index.json"])
    assert result["uploaded"] is False
    assert result["indexSha256"] == digest(REGISTRY / "index.json")
    assert result["tested"]["rhythm"] == {"phase":3,"rhythm":3}
    if c.examples:
        assert result["examples"]["rhythm"]["passed"] == 2
        assert result["examples"]["rhythm"]["calls"] == 3
    assert set(shell_json(args+["--changed","plugins/phase/src/main.wat"])["tested"]) >= {"phase","rhythm"}
    down = shell_json(args+["--changed","plugins/rhythm/src/main.wat"])
    assert set(down["tested"]) == {"rhythm"} and down["staged"] == ["phase","rhythm"]
    plan = shell_json([sys.executable,"-B",REGISTRY / "tools/release.py","--folder",dist,
                       "--id","rhythm","--version","1.0.0","--repository","JackShort/PsychoEngine","--commit",ZERO])
    assert plan["uploaded"] is False and plan["sha256"] == digest(dist / "archives/rhythm-1.0.0.zip")
    return dist, result


def write(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def bump(source, version):
    path = source / "plugin.json"
    manifest = json.loads(path.read_text())
    manifest["version"] = manifest["wasm"]["manifest"]["version"] = version
    write(path, manifest)


def author(c, folder):
    path = folder / "new"
    create = ["plugin","create","counter","--path",path,"--version","1.4.0","--key","cli-create"]
    created = c.invoke(create)
    assert created == c.invoke(create)
    assert created["release"]["version"] == "1.4.0"
    c.invoke(["plugin","create","occupied","--path",path,"--key","cli-create"], error="request_key_mismatch")
    grant = {"counter":["request.read"]}
    tested = c.invoke(["plugin","test",str(path),"--allow",json.dumps(grant)])
    assert tested["tests"][0]["passed"] == 2
    assert "examples" not in tested
    if c.examples:
        case = path / "examples/use.psy"
        correct = case.read_text()
        case.write_text("try { await call('registry.list', {}) } catch (e) {} return 1")
        c(KIND+"test",path=str(path),allow=grant,examples=True,error="example operation unavailable")
        case.write_text("return await call('plugin.run',{id:'stranger'})")
        c(KIND+"test",path=str(path),allow=grant,examples=True,error="undeclared plugin")
        case.write_text("return await call('plugin.inspect',{id:'counter'})")
        assert c(KIND+"test",path=str(path),allow=grant,examples=True)["examples"]["calls"] == 1
        case.write_text(correct)
    c.invoke(["--grants","read","plugin","test",str(path),"--allow",json.dumps(grant)], error="capability_denied")
    outside = folder / "outside.md"
    original = path / "README.md"
    text = original.read_text()
    outside.write_text("outside")
    original.unlink()
    original.symlink_to(outside)
    c(KIND+"inspect", path=str(path), error="symbolic")
    original.unlink()
    original.write_text(text)
    output = folder / "stage"
    release = c.invoke(["plugin","publish",path,"--output",output,"--allow",json.dumps(grant),"--key","publish-1"])
    assert not release["uploaded"] and digest(Path(release["archive"])) == release["release"]["sha256"]
    archive = c(KIND+"inspect",path=release["archive"])
    assert archive["release"] == created["release"]
    project = path / "plugin.json"
    manifest = json.loads(project.read_text())
    old = json.loads(project.read_text())
    manifest["engine"] = ">=999"
    write(project, manifest)
    assert c(KIND+"inspect",path=str(path))["compatible"] is False
    c(KIND+"test",path=str(path), allow=grant, error="no compatible")
    write(project, old)
    original.write_text("different bits\n")
    c(KIND+"publish",True,path=str(path),output=str(output),allow=grant,error="immutable release")
    original.write_text(text)
    c.invoke(["--root",str(path),"plugin","inspect",release["archive"]],error="outside")
    return release["release"]["sha256"]


def registries(c, folder, dist):
    plugins = folder / "source/plugins"
    for name in ("phase","rhythm"):
        shutil.copytree(REGISTRY / "plugins" / name, plugins / name)
    c.invoke(["registry","add","unreadable","--source","github:owner/private","--key","commit-required"],
             error="commit")
    c("registry.add", True, id="unreadable", source="github:owner/private",commit=ZERO,error="online")
    gh = c("registry.add",True,id="mirror",source="github:owner/private",commit=ZERO,mirror=str(dist))
    assert gh["source"]["mirror"] and gh["releases"] >= 2
    assert c("registry.list")["count"] == 1
    assert c.invoke(["--actor","independent","registry","list"])["count"] == 0
    inspected = c(KIND+"inspect",id="phase",registry="mirror",file="examples/use.psy")
    assert inspected["text"].startswith("const clock")
    origins = inspected["source"]
    assert origins["kind"] == "githubMirror" and origins["commit"] == ZERO
    assert origins["index"] == gh["digest"] and len(origins["identity"]) == 64
    assert "owner/private" not in json.dumps(origins)
    verified = c(KIND+"test",id="phase",registry="mirror",allow={"phase":["request.read","time.tick"]})
    assert verified["lock"]["phase"]["source"] == origins
    c("registry.remove", True, id="mirror", expected=gh["digest"])
    nested = c("registry.add",True,id="single",source="https://github.com/owner/utility",
               commit=ZERO,mirror=str(plugins.parent),layout="package",prefix="plugins/phase")
    assert nested["releases"] == 1
    c("registry.remove",True,id="single",expected=nested["digest"])
    zip_path = dist / "archives/phase-1.2.0.zip"
    original = zip_path.read_bytes()
    zip_path.write_bytes(original[:-1] + bytes([original[-1]^128]))
    c("registry.add",True,id="corrupt",source=str(dist),error="integrity mismatch")
    zip_path.write_bytes(original)
    repo = c.invoke(["registry","add","source","--source",str(plugins.parent),"--key","add-cli"])
    assert repo["releases"] == 2
    assert c.invoke(["plugin","search","timing"])["total"] == 2
    assert c.invoke(["plugin","inspect","phase@1.2.0"])["release"]["id"] == "phase"
    assert c(KIND+"search", query="window", compatible=True)["total"] == 1
    assert c(KIND+"inspect", id="phase")["release"]["sha256"] == digest(zip_path)
    docs = plugins / "phase/README.md"
    text = docs.read_text()
    docs.write_text("altered")
    c("registry.add",True,id="source",expected=repo["digest"],source=str(plugins.parent),error="immutable release")
    assert c(KIND+"inspect", id="phase")["text"] == text
    docs.write_text(text)
    return plugins, repo


def templates(c, folder):
    results = {}
    for profile, name in (("simulation-v2", "tickcount"), ("gpu", "signal")):
        path = folder / name
        info = c(KIND+"create",True,id=name,path=str(path),template=profile)
        assert info["release"]["abi"] == 2
        tested = c(KIND+"test",**info["next"]["args"],**({"examples":True} if c.examples else {}))
        if c.examples:
            assert tested["examples"]["passed"] == 1
        report = tested["tests"][0]
        if profile == "gpu":
            assert not (path / "src/main.wat").exists()
            assert info["release"]["extension"]["gpuPasses"] == 3
            assert report["gpu"]["deviceExecuted"] is False
            assert [p["id"] for p in report["gpu"]["passes"]] == ["prepare","animate","draw"]
            shader = path / "shaders/position.wgsl"
            source = shader.read_text()
            shader.write_text("invalid WGSL")
            c(KIND+"test",error="host validation",**info["next"]["args"])
            shader.write_text(source)
        else:
            assert info["release"]["extension"]["channelBytes"] == {"count":4}
            assert report["passed"] == 2
        results[profile] = report
    return results


def global_lock(c, allow):
    auth = {"id":"rhythm","global":True}
    empty = c(KIND+"list")
    preview = c(KIND+"install", dryRun=True, **auth)["details"]
    assert preview["executed"] is False and preview["required"] == allow
    assert c(KIND+"list") == empty
    c(KIND+"install",True,error="plugin_permissions",allow={"rhythm":allow["rhythm"]},**auth)
    c(KIND+"install",True,error="exactly match",allow={"phase":["request.read"]},**auth)
    c(KIND+"install",True,error="no compatible",allow=allow,sha256="f"*64,**auth)
    result = c.invoke(["plugin","install","rhythm","--global","--allow",json.dumps(allow),"--key","install-cli"])
    installed = c(KIND+"list")
    assert installed["digest"] == result["details"]["digest"] and installed["count"] == 2
    assert c.invoke(["plugin","test","--global"])["ok"]
    removed = c(KIND+"remove", True, expected=installed["digest"], **auth)
    assert set(removed["details"]["removed"]) == {"phase","rhythm"}
    assert c(KIND+"list")["count"] == 0
    c(KIND+"rollback",True,to=installed["digest"],allow=allow,**{"global":True})
    assert c(KIND+"list")["digest"] == installed["digest"]
    return installed


def game(c, folder, allow, installed):
    game = folder / "game"
    base = c.open(game)
    args = {"id":"rhythm","base":base,"fromGlobal":True}
    c(KIND+"install", True, error="plugin_permissions", **args)
    draft = c(KIND+"install", True, stage=True, allow=allow, **args)
    assert c.current() == base
    assert draft["details"]["plan"]["order"] == ["phase","rhythm"]
    commit = c("tx.commit",True,base=base,stageId=draft["stageId"])
    first = commit["revision"]
    assert c(KIND+"list")["lock"] == installed["lock"]
    c("scene.patch",True,base=first,ops=[{"op":"game.set","field":"packageLock","value":{}}],error="packageLock")
    assert c.current() == first
    assert c("plugin.run",id="phase",args=[30],tick=65)["report"]["result"]["value"] == 5
    c("plugin.remove",True,base=first,id="phase",error="package")
    c(KIND+"remove",True,base=first,id="phase",error="required by")
    c(KIND+"remove",True,base=base,id="rhythm",error="revision_conflict")
    ps = (REGISTRY / "plugins/rhythm/examples/use.psy").read_text()
    result = c("script.run", True, source=ps)["result"]
    assert result["output"] == [5] and result["value"] == 1
    ps = """const proof = await call("plugin.package.test", {id:"rhythm"})
const pins = await call("plugin.package.list", {})
return {order:proof.plan.order, sha:pins.lock.phase.sha256}"""
    proof = c("script.run",True, source=ps)["result"]
    assert proof["order"] == ["phase","rhythm"] and proof["sha"] == installed["lock"]["phase"]["sha256"]
    tools = mcp(c)
    rules = """function step(frame) {
  if (frame.tick === 1) return {plugins:{clock:{plugin:"phase",args:[30]}}}
  if (frame.tick === 2) return {plugins:{gate:{plugin:"rhythm",args:[frame.plugins.clock.value,6]}}}
  if (frame.tick === 3) return {state:{offset:frame.plugins.gate.output[0],accepted:frame.plugins.gate.value}}
  return {}
}
return {step}"""
    rev = c("scene.patch",True,base=first,ops=[
        {"op":"script.set","id":"game","source":rules},
        {"op":"game.set","field":"name","value":"Preserve unrelated edits"}
    ])["revision"]
    run = c("run.start",True,revision=rev)
    stepped = c("run.step",True,run=run["run"],expectedTick=0,ticks=4)
    view = c("play.inspect",run=run["run"])
    assert view["tick"] == 4 and view["state"] == {"offset":1,"accepted":1}, view
    c("workspace.sync",True,base=rev)
    written = json.loads((game / "game.json").read_text())
    assert written["packageLock"] == installed["lock"] and str(folder) not in json.dumps(written["packageLock"])
    binary_path = folder / "binary"
    shutil.copytree(REGISTRY / "plugins/phase",binary_path)
    manifest = json.loads((binary_path / "plugin.json").read_text())
    manifest["wasm"]["entry"] = "src/main.wasm"
    manifest["files"][manifest["files"].index("src/main.wat")] = "src/main.wasm"
    write(binary_path / "plugin.json",manifest)
    raw = base64.b64decode(written["play"]["plugins"]["phase"]["wasm"])
    (binary_path / "src/main.wasm").write_bytes(raw)
    (binary_path / "src/main.wat").unlink()
    binary = c(KIND+"test",path=str(binary_path),allow={"phase":allow["phase"]})["lock"]["phase"]
    assert binary["runtime"] == installed["lock"]["phase"]["runtime"]
    assert binary["sha256"] != installed["lock"]["phase"]["sha256"]
    assert binary["source"]["kind"] == "archive" and binary["source"]["identity"] == binary["sha256"]
    return first, rev, {"tools":tools,"state":view["state"],"nativeDigest":stepped["digest"],
                        "example":result,"precompiledRuntime":binary["runtime"]}


def versions(c, plugins, old, allow, first, rev):
    bump(plugins / "phase","1.3.0")
    update = {"id":"source","source":str(plugins.parent)}
    c("registry.add",True,error="expected",**update)
    refresh = c("registry.add",True,expected=old["digest"],**update)
    assert c(KIND+"list")["lock"]["phase"]["version"] == "1.2.0"
    preview = c(KIND+"update",base=rev,id="rhythm",dryRun=True)["details"]
    changed = {"phase":allow["phase"]}
    assert preview["required"] == changed
    c(KIND+"update",True,base=rev,id="rhythm",error="plugin_permissions")
    assert c.current() == rev
    upgraded = c(KIND+"update",True,base=rev,id="rhythm",allow=changed)
    new = upgraded["revision"]
    assert upgraded["details"]["lock"]["phase"]["version"] == "1.3.0"
    assert upgraded["details"]["lock"]["phase"]["source"]["index"] == refresh["digest"]
    assert upgraded["details"]["lock"]["rhythm"]["source"]["index"] == old["digest"]
    bump(plugins / "phase","1.4.0")
    cases = plugins / "phase/tests/cases.json"
    tests = json.loads(cases.read_text())
    tests[0]["expect"]["value"] = 800
    write(cases, tests)
    c("registry.add",True,expected=refresh["digest"],**update)
    c(KIND+"update",True,id="rhythm",base=new,allow=changed,error="mismatch at")
    assert c.current() == new
    restore = c(KIND+"rollback",True,base=new,to=first,allow=changed)
    restored = restore["revision"]
    assert c(KIND+"list")["lock"]["phase"]["version"] == "1.2.0"
    assert c("project.inspect")["game"]["name"] == "Preserve unrelated edits"
    assert c(KIND+"test",id="rhythm")["ok"]
    assert c(KIND+"list",revision=new)["lock"]["phase"]["version"] == "1.3.0"
    c(KIND+"rollback", True,base=restored,to="r_missing",error="unrelated histories")
    forget = c("scene.patch",True,base=restored,ops=[
        {"op":"script.set","id":"game","source":"function step(f){return {}} return {step}"}
    ])["revision"]
    removed = c(KIND+"remove",True,base=forget,id="rhythm")
    assert set(removed["details"]["removed"]) == {"phase","rhythm"} and c(KIND+"list")["count"] == 0
    return {"original":first,"upgraded":new,"restored":restored,
            "before":restore["details"]["previous"],"after":restore["details"]["digest"],
            "preserved":"Preserve unrelated edits"}


def legacy(c, folder):
    source = REGISTRY / "plugins/phase"
    manifest = json.loads((source / "plugin.json").read_text())
    rev = c.current()
    args = {"id":"lone", "base":rev, "manifest":manifest["wasm"]["manifest"],
            "grants":manifest["permissions"], "wat":(source / "src/main.wat").read_text()}
    applied = c("plugin.install",True,**args)
    assert c("plugin.run", id="lone",tick=34,args=[30])["report"]["result"]["value"] == 4
    assert c(KIND+"list")["count"] == 0
    c("plugin.remove",True,id="lone",base=applied["revision"])


def simulation(c, folder):
    local = folder / "simulation"
    c(KIND+"create",True,id="pulse",path=str(local))
    manifest = json.loads((local / "plugin.json").read_text())
    cost = {"fuel":12000,"memoryPages":1,"hostCalls":1,"outputs":1}
    permissions = ["channel.write"]
    manifest.update(resources=cost, permissions=permissions, capabilities=["signals.counter"])
    manifest["wasm"]["manifest"].update(abi=2,profile="simulation-v2",capabilities=permissions,limits=cost,
        imports=["psy_v2.publish"],simulation={"systems":["prePhysics","postPhysics"],"stateBytes":4,
        "channels":{"counter":{"maxBytes":4}}})
    write(local / "plugin.json",manifest)
    key = 2166136261
    for byte in b"counter":
        key = ((key ^ byte) * 16777619) & 0xFFFFFFFF
    (local / "src/main.wat").write_text(f"""(module
  (import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "state_ptr") (result i32) i32.const 32)
  (func (export "step") (param i32) (result i32)
    i32.const 32 i32.const 32 i32.load i32.const 2 i32.add i32.store
    i32.const {key} i32.const 32 i32.const 4 i32.const 0 i32.const 0 call $publish drop
    i32.const 0))""")
    write(local / "tests/cases.json",[{"name":"bothPhases","case":{"ticks":6},
        "expect":{"tick":6,"channels":{"counter":{"preview":[24,0,0,0]}}}}])
    allow = {"pulse":permissions}
    tested = c(KIND+"test",path=str(local),allow=allow)
    assert tested["tests"][0]["passed"] == 1
    applied = c(KIND+"install",True,base=c.current(),path=str(local),allow=allow)
    assert applied["details"]["tests"] == tested["tests"]
    assert c(KIND+"test",id="pulse")["tests"] == tested["tests"]
    return tested["tests"][0]


def run(engine, folder, web):
    c = CLI(engine, folder)
    signature = digest(c.engine)
    dist, catalog = repository_check(c, folder, signature)
    created = author(c, folder)
    starters = templates(c,folder)
    plugins, repo = registries(c,folder,dist)
    reviewed = json.loads((REGISTRY / "permissions.json").read_text())
    allow = {key: reviewed[key] for key in ("phase","rhythm")}
    installed = global_lock(c,allow)
    pin = installed["lock"]["phase"]["source"]
    assert pin["abi"] == 1 and pin["targets"] == ["headless","web"]
    assert pin["kind"] == "snapshot" and pin["identity"] == pin["index"] == repo["digest"]
    first, rev, observed = game(c,folder,allow,installed)
    if web:
        path = folder / "game/dist/browser"
        c.invoke(["export",str(folder / "game"),"--output","dist/browser"])
        c.invoke(["verify",str(path)])
        module = next(path.rglob("world.json")).parent
        observed["browser"] = shell_json(["node",ROOT / "tests/plugins/plugin_packages.mjs",module,observed["nativeDigest"]])
    changes = versions(c,plugins,repo,allow,first,rev)
    legacy(c,folder)
    v2 = simulation(c,folder)
    archive = installed["lock"]["phase"]["sha256"] + ".zip"
    file = next(c.state.rglob(archive))
    data = file.read_bytes()
    file.write_bytes(data[:-1] + bytes([data[-1]^64]))
    c(KIND+"test",error="integrity check",**{"global":True})
    file.write_bytes(data)
    assert c(KIND+"test",**{"global":True})["ok"]
    assert digest(c.engine) == signature
    return {"engineSha256":signature,"calls":c.sequence,"generatedPackageSha256":created,
            "repository":catalog,"installed":installed["lock"],"runtime":observed,"templates":starters,
            "upgrade":changes,"simulationV2":v2,"legacyV1":True,"refusals":c.refusals,
            "github":"local mirror only","uploaded":False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT / "target/release/engine")
    parser.add_argument("--web",action="store_true",help="verify the sealed player module in Node")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="packages-",dir=ROOT / "target") as directory:
        print(json.dumps(run(args.engine,Path(directory),args.web),indent=2))
