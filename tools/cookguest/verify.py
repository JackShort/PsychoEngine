"""Exercise pinned package tools via pure Wasm, project CLI and dynamic MCP.
Run from a reviewed checkout with ENGINE set to an absolute SDK launcher.
"""
import argparse
import base64
import hashlib
import json
from math import isclose
from pathlib import Path
import subprocess
import sys

TOOLS = Path(__file__).resolve().parents[1]
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))

import guestbuild as gb
import assemble


def close(a, b):
    if type(a) in (int, float) and type(b) in (int, float):
        if type(a) == type(b) == int:
            return a == b
        return isclose(a, b, rel_tol=1e-14, abs_tol=1e-15)
    if type(a) != type(b):
        return False
    if isinstance(a, list):
        return len(a) == len(b) and all(close(x, y) for x, y in zip(a, b))
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(close(a[k], b[k]) for k in a)
    return a == b


def mcp(project, method, **params):
    msg = dict(jsonrpc="2.0", id=1, method=method, params=params)
    line = subprocess.run(
        [project.binary, "mcp", "--session", project.session, "--tools", "plugin"],
        env=project.env, cwd=project.temp, input=json.dumps(msg) + "\n", text=True,
        capture_output=True, timeout=120, check=True)
    data = json.loads(line.stdout)
    assert data.get("id") == 1 and "error" not in data, str(data)[:512]
    return data["result"]


def tools(project):
    available = mcp(project, "tools/list")["tools"]
    ids = [t["name"] for t in available if t["name"].startswith("pkg_")]
    assert len(set(ids)) == len(ids), "Duplicate MCP package tool name"
    return {t["name"]: t for t in available if t["name"] in ids}


def release(project, name):
    return project.call("plugin.package.list")["lock"][name]["sha256"]


def hashes(response):
    return {k: f["metadata"]["sha256"] for k, f in response["files"].items()}


def artifact(project, invocation, key):
    """Keep one artifact identity across bounded replies, including large JSON."""
    ref = invocation["files"][key]
    row = project.call("artifact.read", id=ref["id"])
    raw = bytearray()
    while True:
        assert all(row[k] == ref[k] for k in ("id", "kind", "bytes", "digest", "revision"))
        assert row["kind"] == "application/json"
        if row["encoding"] == "json":
            assert not raw
            return row["data"]
        assert row["encoding"] == "base64" and row["offset"] == len(raw)
        part = base64.b64decode(row["data"], validate=True)
        assert part and len(raw) + len(part) <= ref["bytes"]
        raw.extend(part)
        if len(raw) == ref["bytes"]:
            assert hashlib.sha256(raw).hexdigest() == ref["metadata"]["sha256"]
            return json.loads(raw)
        assert row["next"] == len(raw)
        row = project.call("artifact.read", id=ref["id"], offset=len(raw), bytes=262144)


def cook(project, name, lock, method, args, key, **params):
    return project.call("plugin.cook", id=name, method=method, sha256=lock,
                        args=args, requestKey=key, **params)
def examples(project, name, available=None, *, verbose=False):
    """Every published JSON example must resolve to the same locked guest."""
    if available is None:
        available = tools(project)
    root = ROOT / "plugins" / name
    lock = release(project, name)
    found = project.call("plugin.tools", id=name)["rows"]
    catalog = {r["method"]: r for r in found}
    declarations = json.loads((root / "cook/tools.json").read_text())
    assert catalog.keys() == declarations.keys() and len(found) == len(catalog)
    out = {}
    seed = None
    for method, meta in declarations.items():
        row = catalog[method]
        assert row["sha256"] == lock and row["package"] == name
        assert row["operation"] == "plugin.cook" and row["mcp"] in available
        args = meta.get("example", {})
        assert close(row["example"], args)
        # These examples are document workflows. Keep the source artifact
        # in the same authorized session, without writing any project data.
        dependency = (name in {"atmosphere", "vegetation", "character-animation"}
                      and method not in {"create", "describe"})
        linked = {}
        if dependency:
            assert seed, "Run create before its consumers"
            linked = dict(files=[dict(id="source", artifact=seed)])
        ref = json.loads(subprocess.check_output(
            ["node", TOOLS / "cookcheck.mjs", root, method, json.dumps(args, separators=(",", ":")),
             *(["source=:create"] if dependency else [])]))
        key = name + "-" + method
        cli = cook(project, name, lock, method, args, "cli-" + key, **linked)
        if method == "create" and "source" in cli["files"]:
            seed = cli["files"]["source"]["id"]
        other = mcp(project, "tools/call", name=row["mcp"],
                    arguments=dict(session=project.session, args=args, requestKey="mcp-" + key, **linked))
        assert not other["isError"], str(other)[:512]
        proxy = other["structuredContent"]
        assert close(ref["report"], cli["report"]), key
        assert cli["report"] == proxy["report"] and cli["cost"] == proxy["cost"], key
        assert cli["sha256"] == proxy["sha256"] == lock
        assert hashes(cli) == hashes(proxy) == ref["hashes"], key
        out[method] = dict(mcp=row["mcp"], cost=cli["cost"], artifacts=hashes(cli))
        if verbose:
            print(name, method, "matched", flush=True)
    return dict(release=lock, authoring=gb.sha((root / "bin/cook.wasm").read_bytes()), examples=out)
def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("ids", nargs="+")
    ap.add_argument("--out", type=Path)
    args = ap.parse_args()
    results = {}
    for name in args.ids:
        with gb.sandbox() as p:
            assert not tools(p)
            head = assemble.install(p, [name])
            available = tools(p)
            checked = examples(p, name, available, verbose=True)
            assert {r["mcp"] for r in checked["examples"].values()} == set(available)
            assert p.call("session.attach")["revision"] == head
            results[name] = checked
    if args.out:
        gb.write(args.out.resolve(), results)


if __name__ == "__main__":
    main()
