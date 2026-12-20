"""Use the documented program and both remote adapters on one prepared model."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from model_mesh import Client, make_project, reject, root


def via_mcp(client, request):
    calls = [("initialize", {}), ("tools/list", {}), ("tools/call", {
        "name": "models_refinement", "arguments": dict(request, session=client.session)})]
    wire = "".join(json.dumps(dict(jsonrpc="2.0", id=i, method=m, params=p))+"\n"
                   for i, (m, p) in enumerate(calls))
    run = subprocess.run([client.binary, "mcp", "--tools", "models"], cwd=root, env=client.env,
                         input=wire, capture_output=True, text=True, timeout=40, check=True)
    data = {r["id"]: r["result"] for r in map(json.loads, run.stdout.splitlines()) if "result" in r}
    entry = next(t for t in data[1]["tools"] if t["name"] == "models_refinement")
    assert not entry["annotations"]["readOnlyHint"]
    fields = entry["inputSchema"]["properties"]
    assert fields["settings"]["properties"]["contourSupport"]["type"] == "boolean"
    assert fields["settings"]["properties"]["nearSupportKiB"]["maximum"] == 32
    assert set(fields["mode"]["enum"]) == {"auto", "on", "off"}
    assert not data[2].get("isError"), data[2]
    return data[2]["structuredContent"]


def check(client, base):
    def inspect(rev):
        return client("asset.inspect", revision=rev, id="crown", verify=True)
    original = inspect(base)
    asset = original["asset"]
    assert not asset["distribute"] and "clustered" not in asset["settings"]
    identity = dict(id="crown", digest=asset["digest"])
    expected = dict(contourSupport=True, pageKiB=144)
    preview = dict(identity, mode="on", settings=expected, base=base, dryRun=True, requestKey="peek")
    a = client("models.refinement", **preview)
    b = via_mcp(client, dict(preview, requestKey="another-peek"))
    assert b["details"] == a["details"] and b["details"]["configured"] == expected
    assert b["details"]["sha256"] == original["sha256"]
    assert client("session.attach")["revision"] == base
    for k, (changes, reason) in enumerate([
            (dict(digest="0"*64), "digest changed"),
            (dict(mode="off"), "require mode on"),
            (dict(settings={"distribute": True}), "distribute"),
            (dict(settings={"pageKiB": 4096}), "pageKiB"),
            (dict(settings={"nearSupportKiB": 33}), "nearSupportKiB")]):
        request = dict(preview, **changes)
        request.update(requestKey=f"invalid-{k}", dryRun=False)
        reject(client, "models.refinement", reason, **request)
        assert client("session.attach")["revision"] == base
    doc = (root/"docs/clustered-geometry.md").read_text()
    source = doc.split("### Change a prepared model", 1)[1].split("```js\n", 1)[1].split("```", 1)[0]
    job = dict(source=source, input={"id": "crown"}, requestKey="change-policy")
    changed = client("script.run", **job)
    assert client("script.run", **job) == changed
    result = changed["result"]
    assert result["details"] == a["details"]
    after = inspect(result["revision"])
    assert after["asset"] == dict(asset, settings=dict(asset["settings"], clustered=expected))
    assert after["sha256"] == original["sha256"]
    assert after["users"] == original["users"]
    noop = client("script.run", **dict(job, requestKey="same-policy"))["result"]
    assert not noop["details"]["changed"] and noop["revision"] == result["revision"]
    program = (root/"docs/near-support.md").read_text().split("```js\n", 1)[1].split("```", 1)[0]
    near = client("script.run", source=program, input={"id": "crown"}, requestKey="near")["result"]
    assert near["details"]["configured"] == dict(expected, nearSupportKiB=20)
    assert near["details"]["previous"] == expected
    assert inspect(near["revision"])["sha256"] == original["sha256"]
    off = via_mcp(client, dict(identity, mode="off", base=near["revision"], requestKey="disable"))
    assert off["details"]["previous"] == dict(expected, nearSupportKiB=20) and off["details"]["configured"] is False
    restored = client("models.refinement", **identity, mode="auto", base=off["revision"],
                      requestKey="automatic")
    assert restored["details"]["previous"] is False
    assert inspect(restored["revision"])["asset"] == asset
    return {"adapters": ["cli", "mcp", "psychoscript"], "invalid": 5, "restored": True,
            "asset": asset["digest"], "sha256": original["sha256"], "policy": near["details"]["configured"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="refinement-api-") as tmp:
        client = Client(args.engine.resolve(), Path(tmp)/"state")
        _, initial = make_project(client, Path(tmp))
        print(json.dumps(check(client, initial), indent=2))
