"""Acceptance checks for a local, independently authored package on a pinned SDK.

Inputs are maintainer-reviewed local packages, a reviewed permission map and
an external SDK fingerprint. This never publishes a release or writes the SDK.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

import guestbuild as gb


def fingerprint(kit, pin):
    report = json.loads(subprocess.check_output(
        [sys.executable, "-B", kit/"scripts/plugin-sdk.py", kit,
         "--verify", "--expect", pin], text=True, timeout=90))
    assert report["sha256"] == pin
    manifest = json.loads((kit/"sdk.json").read_text())
    executable=next((item for item in ("bin/pe","bin/pe.exe","bin/outer-engine","bin/outer-engine.exe")
                     if item in manifest["files"]),None)
    if executable is None:raise ValueError("Unrecognized development SDK executable")
    identities = {key:manifest["files"][key]["sha256"] for key in
                  (executable, "target/client/player_bg.wasm", "target/client/player.js",
                   "sdk/simulation/mod.rs", "sdk/simulation/types.rs", "sdk/simulation/psy_v2.h",
                   "docs/simulation-extensions.md","docs/extension-gpu.md")}
    return dict(report=report, identities=identities, provenance=manifest.get("provenance"))


def mcp(project, operation, **parameters):
    group = operation.split(".")[0]
    name = operation.replace(".","_")
    sequence = [
        ("initialize", dict(protocolVersion="2025-11-25",capabilities={},
                            clientInfo=dict(name="guest-acceptance",version="1"))),
        ("notifications/initialized",{}),
        ("tools/list",{}),
        ("tools/call", dict(name=name,arguments=dict(session=project.session,**parameters)))
    ]
    frames = []
    for i,(method,params) in enumerate(sequence):
        frame = dict(jsonrpc="2.0", method=method, params=params)
        if i != 1:
            frame["id"] = i
        frames.append(json.dumps(frame))
    raw = subprocess.check_output(
        [project.binary,"mcp","--tools",group],cwd=project.temp,env=project.env,
        input="\n".join(frames)+"\n",text=True,timeout=120)
    replies = [json.loads(row) for row in raw.splitlines()]
    results = {r["id"]:r["result"] for r in replies if "id" in r}
    assert name in {command["name"] for command in results[2]["tools"]}
    assert not results[3].get("isError"), str(results[3])[:600]
    return results[3]["structuredContent"]


def incompatible(p, folder, source, allow):
    bad = p.temp / "future" / source["id"]
    bad.mkdir(parents=True)
    for item in source["files"]:
        dst = bad/item
        dst.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(folder/item,dst)
    gb.write(bad/"plugin.json",dict(source,engine=">=9000.0.0"))
    return p.call("plugin.package.test",path=str(bad),allow=allow,reject="no compatible")


def load(p, folder, base, approved):
    folder = folder.resolve()
    pkg = json.loads((folder/"plugin.json").read_text())
    name = pkg["id"]
    permissions = approved[name]
    assert sorted(permissions) == sorted(pkg["permissions"])
    allow = {name:permissions}
    inspected = p.call("plugin.package.inspect",path=str(folder))["release"]
    request = dict(base=base, id=name, version=pkg["version"], path=str(folder), sha256=inspected["sha256"])
    plan = p.call("plugin.package.install",dryRun=True,**request)["details"]
    assert plan["status"] == "review_permissions" and plan["required"] == allow
    denied = p.call("plugin.package.install",**request,requestKey="denied",reject="plugin_permissions")
    unavailable = incompatible(p, folder, pkg, allow)
    assert p.call("session.attach")["revision"] == base
    result = p.call("plugin.package.install",**request,allow=allow,requestKey="approved")
    lock = result["details"]["lock"][name]
    assert lock["sha256"] == inspected["sha256"] and lock["permissions"] == sorted(permissions)
    revision = result["revision"]
    receipt = p.call("plugin.package.install",**request,allow=allow,requestKey="approved")
    assert receipt["revision"] == revision
    assert p.call("session.attach")["revision"] == revision
    tools = mcp(p,"plugin.package.test",id=name)
    assert tools["ok"] and tools["lock"][name] == lock
    inspection = mcp(p, "plugin.inspect", id=name, sdk="typescript")
    guest = inspection["plugins"][0]
    assert guest["id"] == name and guest["grants"] == sorted(permissions)
    example = p.call("script.run",source=(folder/"examples/use.psy").read_text(),
                     requestKey="local-example")["result"]
    report = dict(id=name,release=inspected,revision=revision,lock=lock,example=example,
                  mcpFixtures=tools["tests"],providers=inspection.get("providers",{}),
                  denied=denied["code"],incompatible=unavailable["message"],
                  gpu=(guest.get("gpu") or {}).get("estimate"))
    return report
def withdraw(p, report, name):
    """Take out an installed package, restore its pinned revision, then remove it again."""
    source = report["revision"]
    approved = {name:report["lock"]["permissions"]}
    gone = p.call("plugin.package.remove",id=name,base=source,requestKey="remove")["revision"]
    assert p.call("plugin.package.list")["count"] == 0
    assert not p.call("plugin.inspect").get("providers")
    restored = p.call("plugin.package.rollback",to=source,base=gone,allow=approved,
                      requestKey="roll-back")["revision"]
    assert p.call("plugin.package.list")["lock"][name] == report["lock"]
    if report["providers"]:
        assert p.call("plugin.inspect")["providers"] == report["providers"]
    assert p.call("plugin.package.test",id=name)["ok"]
    removed = p.call("plugin.package.remove",id=name,base=restored,
                     requestKey="remove-again")["revision"]
    current = p.call("plugin.inspect")
    assert not current["plugins"] and not current.get("providers")
    assert p.call("plugin.package.list")["count"] == 0
    return dict(rollback=restored,removed=removed)


def verify_module(p, rev, key):
    started = p.call("run.start",revision=rev,requestKey=key+"/start")
    stepped = p.call("run.step",run=started["run"],expectedTick=0,ticks=4,requestKey=key+"/step")
    state = p.call("play.inspect",run=started["run"])
    p.call("run.stop",run=started["run"],expectedTick=4,requestKey=key+"/stop")
    return dict(digest=stepped["digest"],extensions=state.get("extensions",{}))


def verify_package(folder, approved, *, setup=()):
    with gb.sandbox() as p:
        base = p.base
        if setup:
            base = p.call("scene.patch",base=base,ops=list(setup),requestKey="base")["revision"]
        pristine = verify_module(p, base, "pristine")
        report = load(p,folder,base,approved)
        name = report["id"]
        current = verify_module(p,report["revision"],"loaded")
        changes = withdraw(p,report,name)
        assert verify_module(p,changes["rollback"],"rollback") == current
        cleaned = verify_module(p,changes["removed"],"removed")
        assert not cleaned["extensions"]
        assert cleaned == pristine
        return dict(report,**changes,installed=current,pristine=pristine,cleaned=cleaned)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--permissions",type=Path,required=True)
    parser.add_argument("--pin",required=True,help="Reviewed SHA256 of sdk.json")
    parser.add_argument("--output",type=Path,required=True)
    args = parser.parse_args()
    kit = gb.sdk_root()
    before = fingerprint(kit,args.pin)
    result = verify_package(args.folder,json.loads(args.permissions.read_text()))
    after = fingerprint(kit,args.pin)
    assert before == after
    gb.write(args.output, dict(before=before, package=result, after=after))
    print(result["id"], result["lock"]["version"], result["lock"]["sha256"])
