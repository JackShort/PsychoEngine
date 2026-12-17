"""Exercise MCP catalog rebinding with identical locks in two different sessions."""
import argparse
import json
import tempfile
from pathlib import Path

from toolsets import Bridge, Client, root


def check(binary, package):
    with tempfile.TemporaryDirectory(dir=root/"target", prefix="package-switch-") as folder:
        tmp = Path(folder)
        client = Client(binary, tmp/"state")
        project = tmp/"game"
        client("project.create", path=str(project), template="blank", requestKey="create")
        def connect(key):
            return client("session.open", project=str(project), requestKey=key,
                          capabilities=["read", "stage", "commit", "execute", "acquire"])["session"]

        first = connect("one")
        second = connect("two")
        bridge = Bridge(client, first)
        try:
            # With only the common list and no pinned names, the same catalog
            # remains valid across sessions. No redundant notification.
            common = bridge.catalog()
            assert bridge.use("session.attach", second)["session"] == second
            assert bridge.catalog() == common and bridge.changes == 0
            source = client("plugin.package.inspect", path=str(package), session=first)["release"]
            approved = json.loads((root/"plugins/vfx/tests/permissions.json").read_bytes())
            assert sorted(source["permissions"]) == sorted(approved)
            for s in [first, second]:
                updated = client("plugin.package.install", id="vfx", path=str(package),
                                 base=client("session.attach", session=s)["revision"],
                                 session=s, requestKey="install-"+s, sha256=source["sha256"],
                                 allow={"vfx": approved})
                assert client("session.attach", session=s)["revision"] == updated["revision"]
                client("toolset.load", session=s, domains=["plugin"], requestKey="load-"+s)
            rows = client("plugin.tools", session=first, id="vfx", compact=True)["rows"]
            method = next(r["mcp"] for r in rows if r["method"] == "describe")
            def pinned(tools, session):
                selected = {r["mcp"]: tools[r["mcp"]] for r in rows}
                for tool in selected.values():
                    assert tool["inputSchema"]["properties"]["session"]["const"] == session
                return selected

            start = pinned(bridge.catalog(first), first)
            assert bridge.changes == 0
            for s, stale, count in [(second, first, 1), (first, second, 2)]:
                assert bridge.use("session.attach", s)["session"] == s
                rebound = pinned(bridge.catalog(), s)
                assert rebound.keys() == start.keys()
                assert bridge.changes == count, ("missed session switch", count, bridge.changes)
                assert bridge.use("session.attach", s)["session"] == s
                assert pinned(bridge.catalog(), s) == rebound and bridge.changes == count
                rejected = bridge.rpc("tools/call", dict(name=method,
                    arguments=dict(session=stale, requestKey="stale-"+s)))
                assert rejected["isError"] and "different session" in rejected["content"][0]["text"]
                accepted = bridge.rpc("tools/call", dict(name=method,
                    arguments=dict(session=s, requestKey="valid-"+s)))
                assert not accepted["isError"], str(accepted)[:200]
                assert accepted["structuredContent"]["method"] == "describe"
                assert pinned(bridge.catalog(), s) == rebound and bridge.changes == count
            print("PASS", len(rows), "package tools, A/B/A notifications", bridge.changes,
                  "stale handles refused, same-session and unbound catalogs unchanged")
        finally:
            bridge.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    args = parser.parse_args()
    check(args.engine.resolve(), args.package.resolve())
