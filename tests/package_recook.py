"""Atomic project update/rollback through public CLI, MCP and Psychoscript.

Supply two local reviewed VFX package roots. The project requires a cooked
input for its entire lifetime, including all previews and failure paths.
Use --art for the three licensed inputs and two actual GPU products.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sys
import tempfile

from engine_fixture import Project, ROOT
sys.path.insert(0, str(ROOT/"scripts"))
from author import with_libraries


def graphics_input(p, home, release):
    """Share the original spindle, mask and atlas fixtures across releases."""
    from types import SimpleNamespace
    sys.path.insert(0, str(home))
    from graphics import assets, fixture
    from project import Project as Effect
    host = SimpleNamespace(client=p.call, path=p.root, out=p.temp,
                           release=release, rev=p.call("session.attach")["revision"])
    host.cook = lambda *a: Effect.cook(host, *a)
    art = assets(host)
    # Duplicate licensed bytes under a different ID. Equal content does
    # not turn an unrelated asset into a bound source dependency.
    p.call("asset.import", id="unbound", path="assets/cutout.png",
           settings=dict(interface=True), author="Fixture", license="Original test asset",
           distribute=True, base=host.rev, requestKey="other")
    examples = home.parent / "examples"
    result = p.call("script.run", source=with_libraries(examples/"graphics.psy"),
                    input=dict(effect=fixture(art), files=art["files"],
                               gameplay=(examples/"graphics.game.psy").read_text()),
                    requestKey="graphics")["result"]
    return result, art["files"]


def proof(args, folder, filtered):
    folder.mkdir()
    p = Project(args, folder, capabilities=["read", "execute", "stage", "commit", "acquire"])
    call = p.call
    op = "plugin.package."
    home = args.vfx_tests.resolve()
    allow = {"vfx": json.loads((home/"permissions.json").read_bytes())}

    def inspect(path):
        manifest = call(op+"inspect", path=str(path))["release"]
        assert sorted(manifest["permissions"]) == sorted(allow["vfx"])
        return manifest["sha256"]

    old, new = map(inspect, [args.previous, args.candidate])
    assert old != new

    def head():
        return call("session.attach")["revision"]

    document = 'paired' if args.art else 'receivers'

    def check():
        game = call("project.inspect")["game"]
        play = game["play"]
        assert play["extensionRequirements"]["vfx"]["input"] is True
        active = play["pluginInputs"]["vfx"]
        doc, = call("plugin.documents", id="vfx")["rows"]
        assert doc["digest"] == saved and active["source"] == document
        return dict(release=game["packageLock"]["vfx"]["sha256"], digest=active["digest"],
                    buffers=sorted(active.get("buffers", {})),
                    data=hashlib.sha256(active["data"].encode()).hexdigest())

    def run(key):
        h = call("run.start", revision=head(), seat=0, seed=17, requestKey=key+"-play")
        tick = h["tick"]
        try:
            step = call("run.step", run=h["run"], expectedTick=tick, ticks=15, requestKey=key+"-step")
            tick = step["tick"]
            assert tick == 15
            return step["digest"]
        finally:
            call("run.stop", run=h["run"], expectedTick=tick, requestKey=key+"-stop")

    call(op+"install", base=head(), path=str(args.previous), allow=allow, id="vfx",
         sha256=old, requestKey="first")
    files = []
    if args.art:
        authored, files = graphics_input(p, home, old)
    else:
        authored = call("script.run", source=with_libraries(home/"decals.psy"),
                        input=dict(bare=not filtered, held=True), requestKey="create")["result"]
    saved = authored["digest"]
    origin = head()
    assert authored["revision"] == origin
    original = check()
    if files:
        assert original["buffers"] == ["atlas", "forms"]
    baseline = run("original")
    changes = []
    for action, target, extra in [
        ("update", new, dict(id="vfx", path=str(args.candidate), sha256=new)),
        ("rollback", old, dict(to=origin))
    ]:
        command = op+action
        before = check()
        base = head()
        proposal = dict(base=base, **extra)
        denied = call(command, **proposal, dryRun=True)["details"]
        assert denied["status"] == "review_permissions" and not denied["executed"]
        info = denied["activeInputs"]["vfx"]
        expected = dict(document=document, previous=before["release"], compiled=before["digest"],
                        expected=saved, required=True, sha256=target, requested=False)
        if files:
            expected["assets"] = {}
            for f in files:
                asset = call("asset.inspect", id=f["asset"], verify=True)
                assert asset["sha256"] == f["sha256"] and asset["asset"]["distribute"]
                expected["assets"][f["asset"]] = asset["asset"]["digest"]
        assert info == expected
        req = dict(**proposal, allow=allow)
        spec = dict(sha256=target, document=info["document"], expected=saved, method="create")
        if files:
            spec["files"] = files
        request = dict(**req, recook={"vfx": spec})
        assert not call(command, **proposal, recook=request["recook"], dryRun=True)["details"]["executed"]
        call(command, **req, dryRun=True, reject="plugin_recook_required")
        bad = [dict(sha256="0"*64), dict(expected="0"*64), dict(document="elsewhere"),
               dict(method="undeclared"), dict(expectedCompiled="0"*64),
               dict(files=[dict(id="source", asset="private")]), dict(input="unknown"),
               dict(args=dict(effect=dict(id="other", schema=1, emitters=[])))]
        if files:
            source = next(f for f in files if f["asset"] == "cutout")
            bad.extend(dict(files=[f if f is not source else {**f, **change}
                                   for f in files]) for change in [
                dict(asset="unbound"), dict(sha256="0"*64), dict(id="source"),
                dict(artifact="private"), dict(asset="missing")])
            bad.extend([dict(files=files[:1]), dict(files=files*3), dict(files=[])])
        for i, patch in enumerate(bad):
            call(command, **req, recook={"vfx": {**spec, **patch}},
                 requestKey=action+"-denied-"+str(i), reject="recook")
        call(command, **req, recook={"other": spec}, dryRun=True, reject="active source")
        assert head() == base and check() == before
        preview = call(command, **request, dryRun=True)
        details = preview["details"]
        receipt = details["recooked"]["vfx"]
        assert details["activeInputs"]["vfx"]["requested"] and receipt["sha256"] == target
        assert receipt["digest"] == saved and receipt["cost"]["fuel"] > 0
        assert sorted(receipt["buffers"] or {}) == before["buffers"]
        if files:
            assert len(receipt["files"]) == 3
            assert [{k: row[k] for k in ("id", "asset", "sha256")} for row in receipt["files"]] == files
            for row in receipt["files"]:
                assert row["digest"] == expected["assets"][row["asset"]]
                assert row["bytes"] > 0 and row["mime"]
        mcp = p.mcp(command, **request, dryRun=True)
        assert preview["tree"] == mcp["tree"] and receipt == mcp["details"]["recooked"]["vfx"]
        if action == "rollback":
            script = call("script.run", source='return await call("plugin.package.rollback",ctx.input)',
                          input=dict(**request, dryRun=True), requestKey="script-preview")["result"]
            assert preview["tree"] == script["tree"] and receipt == script["details"]["recooked"]["vfx"]
        assert head() == base and check() == before
        spec["expectedCompiled"] = receipt["compiled"]
        request["requestKey"] = action+"-accepted"
        committed = call(command, **request)
        assert call(command, **request) == committed
        assert committed["tree"] == preview["tree"] and committed["details"]["recooked"]["vfx"] == receipt
        assert head() == committed["revision"] != base
        assert check() == dict(before, release=target)
        assert run(action) == baseline
        changes.append(dict(action=action, receipt=receipt, rejects=len(bad)+2,
                            previewMatches=True, idempotent=True, tick15=baseline))
    assert check() == original
    return dict(filtered=filtered, original=original, preserved=saved, transitions=changes)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("previous", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--art", action="store_true",
                        help="use the reviewed VFX mesh, flipbook and mask fixture")
    parser.add_argument("--engine", type=Path, default=ROOT/"target/debug/engine")
    parser.add_argument("--vfx-tests", type=Path, default=ROOT/"plugins/vfx/tests",
                        help="tests/ from the reviewed VFX source tree")
    parser.set_defaults(client=None, trace=ROOT/"target/debug/examples/trace")
    args = parser.parse_args()
    args.previous, args.candidate = args.previous.resolve(), args.candidate.resolve()
    with tempfile.TemporaryDirectory(prefix="recook-") as directory:
        print(json.dumps([proof(args, Path(directory)/str(i), bool(i)) for i in range(1 if args.art else 2)], indent=2))
