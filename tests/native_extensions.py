"""End-to-end native host test using only this tree's two reviewed C sources.

Use a fresh private output directory. Neither an existing project nor an
operator's installed policy is read. No downloads or registry operations.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
ID = "garden.offset"
PROBE = "garden.probe"
WASM = "garden.shift"
ARGS = dict(delta=[1.5, .25, -1], point=[2.25, 1, 0])
ANSWER = [3.75, 1.25, -1]
GRANTS = ["read", "execute", "stage", "commit", "native"]


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def identity(name, manifest):
    data = dict(id=name, manifest=manifest)
    return sha(json.dumps(data, sort_keys=True, separators=(",", ":")).encode())


def manifest(image, methods, timeout=700):
    return dict(abi=1, profile="native-process-v1", version="1.0.0",
                binarySha256=sha(image.read_bytes()),
                limits=dict(timeoutMs=timeout, inputBytes=8192, outputBytes=8192),
                methods=methods, capabilities=["bake.state", "bake.transform"])


class Client:
    def __init__(self, out, binary):
        self.bin, self.out = binary.resolve(), out
        self.game = out / "project"
        self.env = dict(os.environ, ENGINE_STATE=str(out / "state"))
        for key in ["ENGINE_NATIVE_POLICY", "ENGINE_SOCKET"]:
            self.env.pop(key, None)
        self.session = None
        self.count = 0
        self.denials = []
        self.operator = out / "operator"
        self.operator.mkdir(mode=0o700)
        self.policy = self.operator / "allow.json"

    def __call__(self, op, *, deny=None, write=False, standalone=False, **kw):
        self.count += 1
        if self.session and not standalone:
            kw["session"] = self.session
        if write:
            kw.setdefault("requestKey", "native-" + str(self.count))
        proc = subprocess.run([self.bin, op, "--args", "-"], cwd=ROOT, env=self.env,
                              text=True, input=json.dumps(kw), capture_output=True, timeout=135)
        assert proc.stdout, (op, proc.stderr[:600])
        reply = json.loads(proc.stdout)
        if deny:
            assert proc.returncode and reply["code"] == deny, (op, deny, str(reply)[:800])
            self.denials.append([op, deny])
        else:
            assert not proc.returncode, (op, str(reply)[:800], proc.stderr[:500])
        return reply

    def head(self):
        return self("session.attach")["revision"]

    def install(self, revision, config, **kw):
        return self("native.install", base=revision, write=True, **config, **kw)

    def inspect(self, name=ID):
        return self("native.inspect", id=name)["extensions"][0]

    def approve(self, *rows, path=None):
        to = path or self.policy
        to.write_text(json.dumps(dict(version=1, allow=rows), indent=2))
        to.chmod(0o600)
        self.env["ENGINE_NATIVE_POLICY"] = str(to)

    def compile(self, source, name):
        output = self.operator / name
        subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2",
                        "-I", "sdk/native", source, "-o", output], cwd=ROOT, check=True,
                       timeout=40)
        output.chmod(0o500)
        return output

    def permit(self, config, binary):
        m, name = config["manifest"], config["id"]
        return dict(actor="local", project=str(self.game), id=name,
                    version=m["version"], binarySha256=m["binarySha256"],
                    manifestSha256=identity(name, m), executable=str(binary),
                    grants=config["grants"])


def tools(c, run):
    messages = [
        ("initialize", dict(protocolVersion="2025-11-25", capabilities={},
                            clientInfo=dict(name="native-test", version="1"))),
        ("notifications/initialized", {}), ("tools/list", {}),
        ("tools/call", dict(name="native_inspect", arguments=dict(session=c.session, id=ID))),
        ("tools/call", dict(name="native_run", arguments=dict(
            session=c.session, requestKey="mcp-run", **run)))
    ]
    frames = []
    for n, (method, params) in enumerate(messages):
        frame = dict(jsonrpc="2.0", method=method, params=params)
        if n != 1:
            frame["id"] = n
        frames.append(json.dumps(frame))
    proc = subprocess.run([c.bin, "mcp", "--tools", "native"], cwd=ROOT, env=c.env,
                          capture_output=True, input="\n".join(frames)+"\n", check=True,
                          text=True, timeout=40)
    replies = {v["id"]: v["result"] for v in map(json.loads, proc.stdout.splitlines())
               if "id" in v}
    catalog = {v["name"]: v for v in replies[2]["tools"] if v["name"].startswith("native_")}
    assert len(catalog) == 6
    assert catalog["native_run"]["annotations"]["openWorldHint"]
    assert replies[3]["structuredContent"]["extensions"][0]["pin"] == run["expected"]
    assert replies[4]["structuredContent"]["result"]["position"] == ANSWER
    return sorted(catalog)


def setup(c):
    c("project.create", path=str(c.game), template="blank", write=True)
    default = c("session.open", project=str(c.game), branch="main", write=True)
    assert "native" not in default["capabilities"]
    c.session = default["session"]
    image = c.compile("examples/native/offset.c", "offset")
    probe = c.compile("tests/native-fixture.c", "probe")
    vector = {"type": "vec3"}
    method = dict(mode="query", params=dict(delta=vector, point=vector),
                  results=dict(position=vector))
    base = dict(id=ID, grants=["call.offset", "bake.transform", "bake.state"],
                manifest=manifest(image, dict(offset=method)))
    item = dict(mode="query", params={"fault": {"type": "u32", "max": 9}},
                results={"value": {"type": "vec3", "max": 8}})
    failing = dict(id=PROBE, grants=["call.probe", "bake.state"],
                   manifest=manifest(probe, dict(probe=item), timeout=700),
                   web=dict(kind="bake", method="probe", outputs={
                       "value": dict(target="state", key="checked")}))
    c.install(default["revision"], base, deny="capability_denied")
    opened = c("session.open", project=str(c.game), branch="main", capabilities=GRANTS,
               write=True, standalone=True)
    c.session = opened["session"]
    revision = c("scene.patch", base=opened["revision"], ops=[
        dict(op="script.set", id="game", source="return {step(f){return {}}}"),
        dict(op="create", id="marker", components={
            "Driver": {}, "Visual": dict(kind="box", color="#55c6bc", size=[1, 1, 1])})
    ], write=True)["revision"]
    approval = c.permit(base, image)
    inspected = c("native.inspect", id=ID, manifest=base["manifest"], sdk="c")
    files = inspected["host"]["files"]
    assert files["guest.h"] == (ROOT / "sdk/native/guest.h").read_text()
    assert files["offset.c"] == (ROOT / "examples/native/offset.c").read_text()
    assert files["offset.wat"] == (ROOT / "examples/native/offset.wat").read_text()
    assert inspected["host"]["sdkSha256"] == sha(
        json.dumps(files, sort_keys=True, separators=(",", ":")).encode())
    identity_row = inspected["candidate"]
    assert identity_row["manifestSha256"] == approval["manifestSha256"]
    assert identity_row["interface"]["offset"]["inputWords"] == 6
    c.install(revision, base, deny="native_policy")
    c.install(revision, base, trust=True, deny="unknown_argument")
    c.install(revision, base, executable=str(image), deny="unknown_argument")
    c.approve(approval, path=c.game / "project-policy.json")
    c.install(revision, base, deny="native_policy")
    for edit in [dict(actor="remote"), dict(project=str(c.out)), dict(id=PROBE),
                 dict(binarySha256="0"*64), dict(manifestSha256="0"*64), dict(grants=[])]:
        c.approve(dict(approval, **edit))
        c.install(revision, base, deny="native_policy")
    c.approve(dict(approval, executable=str(probe)))
    c.install(revision, base, deny="native_binary")
    c.approve(approval, c.permit(failing, probe))
    assert c.head() == revision
    return revision, base, failing, approval, c.permit(failing, probe)


def marker(c):
    return c("scene.query", id="marker")["rows"][0]["components"]["Transform"]["translation"]


def authoring(c, out, revision, base, approval, other):
    preview = c.install(revision, base, dryRun=True)
    assert preview["dryRun"] and c.head() == revision
    installed = c.install(revision, base)
    current, key = installed["revision"], installed["details"]["pin"]
    assert key == preview["details"]["pin"] and not c.inspect()["webReady"]
    dependency = "game.nativeExtensions." + ID
    for op, kwargs in [("build.plan", {}), ("build.create", dict(write=True)),
                       ("export.web", dict(path="dist/denied", write=True))]:
        err = c(op, revision=current, deny="native_target", **kwargs)
        assert err["dependencyPath"] == dependency
    out["blocked"] = dependency
    run = dict(revision=current, id=ID, expected=key, method="offset", args=ARGS)
    c("native.run", write=True, deny="native_stale", **dict(run, expected="0"*64))
    c("native.run", write=True, deny="native_denied", **dict(run, method="notGranted"))
    c("native.run", write=True, deny="invalid_request", **dict(run, args={"delta": [1, 2]}))
    c.approve(dict(approval, executable=other["executable"]))
    c("native.run", **run, write=True, deny="native_binary")
    c.approve(approval, other)
    row = c("native.run", **run, requestKey="run-once")
    assert row["result"]["position"] == ANSWER and row["report"]["closed"]
    assert row["report"]["inputBytes"] == 128 and row["report"]["outputBytes"] == 96
    assert c("native.run", **run, requestKey="run-once") == row
    c("native.run", requestKey="run-once", deny="request_key_mismatch",
      **dict(run, args=dict(ARGS, delta=[0, 0, 0])))
    out["run"] = row["report"]
    out["mcp"] = tools(c, run)
    source = """
    const actual=await call("native.run",{...ctx.input,requestKey:"from-program"})
    return actual.result.position
    """
    scripted = c("script.run", source=source, input=run, write=True)
    assert scripted["calls"] == 1 and scripted["result"] == ANSWER
    out["psychoscript"] = scripted["result"]

    # The project selects new bake bindings independently of the manifest.
    bake = dict(kind="bake", method="offset", outputs=dict(
        position=dict(target="transform", entity="marker", property="translation")))
    c.install(current, dict(base, web=bake, grants=["call.offset"]), expected=key,
              deny="native_denied")
    replacement = c.install(current, dict(base, web=bake), expected=key)
    pending = replacement["revision"]
    pin = replacement["details"]["pin"]
    args = dict(base=pending, id=ID, expected=pin, args=ARGS)
    c("native.run", **run, write=True, deny="invalid_request")
    c("build.plan", revision=pending, deny="native_target")
    dry = c("native.bake", **args, dryRun=True)
    assert not dry["details"]["executed"]
    assert c.head() == pending and marker(c) == [0, 0, 0]
    staged = c("native.bake", **args, stage=True, write=True)
    assert staged["details"]["results"] == [dict(position=ANSWER)]
    assert c.head() == pending and marker(c) == [0, 0, 0]
    committed = c("tx.commit", base=pending, stageId=staged["stageId"], write=True)
    assert marker(c) == ANSWER and c.inspect()["webReady"]
    out["bake"] = staged["details"]
    c("build.plan", revision=committed["revision"])
    moved = c("scene.patch", base=committed["revision"], write=True, ops=[
        dict(op="set", entity="marker", component="Transform", field="translation",
             value=[9, 9, 9])])["revision"]
    assert not c.inspect()["webReady"]
    c("build.plan", revision=moved, deny="native_target")
    reverted = c("revision.revert", base=moved, revision=moved, write=True)["revision"]
    assert marker(c) == ANSWER and c.inspect()["webReady"]
    print("CLI, MCP, Psychoscript, staged transform bake and stale-output rollback passed")
    return reverted, pin


def rollback(c, out, revision, probe):
    installed = c.install(revision, probe)
    rev, key = installed["revision"], installed["details"]["pin"]
    args = dict(base=rev, id=PROBE, expected=key, args=dict(fault=0))
    valid = c("native.bake", **args, write=True)
    rev = valid["revision"]
    assert valid["details"]["results"] == [{"value": [0, 2, 1]}]
    args["base"] = rev
    assert c("native.bake", **dict(args, args=dict(fault=2)), dryRun=True)["dryRun"]
    proof = c.inspect(PROBE)["proofSha256"]
    errors = ["native_timeout", "native_guest", "native_protocol", "native_value",
              "native_guest", "native_repeat", "native_value", "native_protocol", "native_exit"]
    out["rollback"] = []
    for i, expected in enumerate(errors, 1):
        start = time.monotonic()
        c("native.bake", **dict(args, args=dict(fault=i)), write=True, deny=expected)
        elapsed = time.monotonic() - start
        if i == 1:
            assert .55 < elapsed < 1.95, elapsed
        assert c.head() == rev and c.inspect(PROBE)["proofSha256"] == proof
        out["rollback"].append(dict(expected=expected, seconds=round(elapsed, 3)))
    assert marker(c) == ANSWER
    print("Guest timeout, framing, refusal, malformed results, nonrepeatability and exit verified")
    return rev, key


def portable(c, out, revision, base, pin):
    wasm_grants = ["method.read", "method.write"]
    config = dict(abi=2, version="1.0.0", profile="simulation-v2", targets=["web", "headless"],
                  imports=["psy_v2.param", "psy_v2.result"], capabilities=wasm_grants,
                  limits=dict(fuel=50000, memoryPages=1, hostCalls=64, outputs=4),
                  simulation=dict(methods=base["manifest"]["methods"]))
    source = (ROOT / "examples/native/offset.wat").read_text()

    def plugin(before, wat):
        reply = c("plugin.install", base=before, id=WASM, manifest=config,
                  grants=wasm_grants, wat=wat, write=True)
        return reply["revision"], reply["details"]["installed"]["digest"]

    def substitute(before, expected, digest):
        selection = dict(base, web=dict(kind="portable", plugin=WASM, digest=digest))
        reply = c.install(before, selection, expected=expected)
        return reply["revision"], reply["details"]["pin"]

    cases = [dict(method="offset", args=item) for item in [
        ARGS, dict(point=[-1e-7, -3456.1307, .003], delta=[1.42e-7, 87.3, -1e-4]),
        dict(point=[.5, 2**-20, -7.25], delta=[-.5, 2**-20, 7.25])
    ]]
    # Signature checks alone cannot tell addition from subtraction.
    wrong, digest = plugin(revision, source.replace("f32.add", "f32.sub"))
    blocked, bad_pin = substitute(wrong, pin, digest)
    c("native.verify", id=ID, base=blocked, expected=bad_pin, cases=cases, write=True,
      deny="native_mismatch")
    assert c.head() == blocked and c.inspect()["proof"] is None
    fixed, digest = plugin(blocked, source)
    err = c("build.plan", revision=fixed, deny="native_target")
    assert err["dependencyPath"].endswith(" -> game.play.plugins." + WASM)
    requested, pin = substitute(fixed, bad_pin, digest)
    c("build.plan", revision=requested, deny="native_target")
    args = dict(id=ID, base=requested, expected=pin, cases=cases)
    preview = c("native.verify", **args, dryRun=True)
    assert preview["details"]["executed"] is False
    ready = c("native.verify", **args, write=True)
    assert ready["details"]["comparison"]["sameWords"]
    assert c.inspect()["webReady"]
    assert c.inspect()["proof"]["results"][0]["position"] == ANSWER
    out["comparison"] = ready["details"]["comparison"]
    out["verification"] = ready["details"]["report"]
    c("build.plan", revision=ready["revision"])
    # A later module edit must invalidate the previous signature and proof.
    stale, _ = plugin(ready["revision"], source.replace("f32.add", "f32.sub"))
    assert not c.inspect()["webReady"]
    c("build.plan", revision=stale, deny="native_target")
    restored = c("revision.revert", revision=stale, base=stale, write=True)["revision"]
    assert c.inspect()["webReady"]
    print("Portable substitution, typed parity and fallback invalidation passed")
    return restored, pin


def exercise(c, build=None, revision=None):
    start = {"build": build} if build else {"revision": revision}
    run = c("run.start", **start, write=True)["run"]
    before = c("play.inspect", run=run)["state"]
    assert before["checked"] == [0, 2, 1]
    rows = []
    tick = 0
    for n in [1, 27, 61]:
        r = c("run.step", run=run, expectedTick=tick, ticks=n-tick, write=True)
        assert r["tick"] == n and not r.get("error"), r.get("error")
        item = c("play.inspect", run=run)
        assert item["state"]["sample"] == [2.25+n/16, 1.25, -1]
        assert item["state"]["checked"] == [0, 2, 1]
        rows.append(dict(tick=n, digest=r["digest"], sample=item["state"]["sample"]))
        tick = n
    c("run.seek", run=run, expectedTick=61, tick=27, write=True)
    repeated = c("run.step", run=run, expectedTick=27, ticks=34, write=True)
    assert repeated["digest"] == rows[-1]["digest"]
    return rows


def delivery(c, out, revision, pin, second, skip):
    # At this point the author already has one baked result and a verified
    # portable simulation. Neither packaging nor gameplay needs the binary.
    c.env.pop("ENGINE_NATIVE_POLICY")
    c("native.run", revision=revision, id=ID, expected=pin, method="offset",
      args=ARGS, write=True, deny="native_policy")
    ordinary = c("session.open", project=str(c.game), branch="main", standalone=True, write=True)
    c.session = ordinary["session"]
    assert "native" not in ordinary["capabilities"] and c.inspect()["webReady"]
    c("native.run", revision=revision, id=ID, expected=pin, method="offset",
      args=ARGS, write=True, deny="capability_denied")
    program = """
    return {step(f){
      const args={point:[2.25,1,0],delta:[f.tick/16,.25,-1]}
      const moved=f.extension("garden.shift").methods.offset(args).position
      return {state:{sample:moved,checked:f.state.checked},
              actors:{marker:{translation:moved}}}
    }}
    """
    revision = c("scene.patch", base=revision, write=True, ops=[
        dict(op="script.set", id="game", source=program)
    ])["revision"]
    out["samples"] = exercise(c, revision=revision)
    c("build.plan", revision=revision)
    if not skip:
        job = c("build.create", revision=revision, write=True)
        result = c("job.wait", job=job["id"], timeoutMs=120000)
        assert result["state"] == "succeeded", str(result)[:900]
        build = result["result"]["build"]
        seal = c("build.verify", build=build)
        exported = c("export.web", path="dist/portable", build=build, write=True)
        assert seal["manifestSha256"] == exported["manifestSha256"]
        player = Path(exported["path"]) / ("app-" + build)
        world = json.loads((player / "world.json").read_text())
        assert "nativeExtensions" not in world["game"]
        assert str(c.operator) not in json.dumps(world)
        assert world["game"]["play"]["state"]["checked"] == [0, 2, 1]
        assert WASM in world["game"]["play"]["plugins"]
        assert all(v.suffix not in (".c", ".wat", ".exe", ".dylib", ".so")
                   for v in player.rglob("*"))
        assert exercise(c, build=build) == out["samples"]
        out.update(build=build, verified=seal["verified"], manifest=seal["manifestSha256"])
    # Removal can run after operator revocation and requires no process.
    first = c("native.remove", base=revision, id=ID, expected=pin, write=True)
    final = c("native.remove", base=first["revision"], id=PROBE, expected=second, write=True)
    assert c("native.inspect")["extensions"] == []
    assert exercise(c, revision=final["revision"]) == out["samples"]
    print("Deployment without approval, replay and operator-independent removal passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--skip-build", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, mode=0o700)
    c = Client(out, args.engine)
    revision, base, probe, allow, other = setup(c)
    data = dict(profile="native-process-v1", host=sha(c.bin.read_bytes()),
                manifestSha256=allow["manifestSha256"], binarySha256=allow["binarySha256"])
    revision, pin = authoring(c, data, revision, base, allow, other)
    revision, second = rollback(c, data, revision, probe)
    revision, pin = portable(c, data, revision, base, pin)
    delivery(c, data, revision, pin, second, args.skip_build)
    data["denials"] = c.denials
    data["requests"] = c.count
    (out / "proof.json").write_text(json.dumps(data, indent=2))
    print(c.count, "requests,", len(c.denials), "expected denials, build", data.get("build"))


if __name__ == "__main__":
    main()
