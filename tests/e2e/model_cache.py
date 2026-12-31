"""Exercise incremental modeling in one long-running MCP authoring process."""
import argparse
import json
from pathlib import Path
import subprocess

from model_authoring import Client, root, workplace


SOURCE = """pub fn model() needs { Recipe } {
    let width = param("width", 1.0)
    part("body", box(width, 2.0, 3.0))
}"""


def run(engine, out):
    c = Client(engine, out / "state")
    project = str(out / "project")
    c("project.create", path=project, requestKey="new")
    first = c("session.open", project=project, branch="main", requestKey="one")
    second = c("session.open", project=project, branch="main", requestKey="two")
    one, two = first["session"], second["session"]
    assert one != two
    with subprocess.Popen([c.binary, "mcp", "--tools", "model,revision"], cwd=root,
                          env=c.env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
        serial = 0

        def rpc(method, request):
            nonlocal serial
            serial += 1
            print(json.dumps(dict(jsonrpc="2.0", id=serial, method=method, params=request)),
                  file=p.stdin, flush=True)
            while True:
                response = json.loads(p.stdout.readline())
                if response.get("method") == "notifications/tools/list_changed":
                    continue
                assert response.get("id") == serial and "result" in response, response
                return response["result"]

        def call(session, name, **data):
            result = rpc("tools/call", dict(name=name.replace(".", "_"),
                                            arguments=dict(session=session, **data)))
            assert not result.get("isError"), result
            return result["structuredContent"]

        def build(session, base, key, hits, **data):
            result = call(session, "model.build", base=base, id="table", requestKey=key,
                          views=[], quality="draft", **data)
            assert result["ms"]["reused"].startswith(f"{hits} of 1 shapes"), result["ms"]
            assert result["triangles"] == 12 and result["report"]["ok"], result
            seen = call(session, "model.inspect", id="table", revision=result["revision"])
            return result | {"digest": seen["digest"]}

        rpc("initialize", {})
        made = build(one, first["revision"], "create", 0, source=SOURCE)
        original = made["revision"]
        repeat = build(one, original, "repeat", 1)
        assert repeat["digest"] == made["digest"]
        separate = build(two, repeat["revision"], "separate", 0)
        assert separate["digest"] == made["digest"]
        changed = build(one, separate["revision"], "resize", 0, params={"width": 4})
        assert changed["digest"] != made["digest"]
        latest = changed["revision"]
        duplicate = build(one, latest, "same", 1)
        assert duplicate["digest"] == changed["digest"]
        peer = build(two, duplicate["revision"], "new-to-peer", 0)
        assert peer["digest"] == changed["digest"]
        older = call(one, "model.inspect", id="table", revision=original)
        newer = call(one, "model.inspect", id="table", revision=latest)
        assert older["digest"] != newer["digest"]
        reverted = call(one, "revision.revert", revision=latest, base=peer["revision"], requestKey="undo")
        restored = build(one, reverted["revision"], "restored", 1)
        assert restored["digest"] == made["digest"]
        assert call(one, "model.inspect", id="table")["digest"] == older["digest"]
        p.stdin.close()
        assert p.wait(timeout=20) == 0
    print("Isolated session reuse, changed geometry, historical reads and undo verified.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "model-cache-") as directory:
        run(options.engine.resolve(), directory)
