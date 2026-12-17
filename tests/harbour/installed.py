"""Exercise the shared agent catalog under one real installation and grant set."""
from compose import ALL, BUDGETS, ROOT, assemble, gb
from pathlib import Path
import sys
import argparse
import json
sys.path.insert(0, str(ROOT / "tools/cookguest"))
import verify
import charges


def check(p, out, full=True):
    if verify.tools(p):
        raise RuntimeError("The catalog test starts with a blank project")
    head = assemble.install(p, ALL, budgets=BUDGETS)
    locks = p.call("plugin.package.list")["lock"]
    assert set(locks) == set(ALL)
    tools = verify.tools(p)
    expected = {}
    for name in ALL:
        tools_meta = json.loads((ROOT / "plugins" / name / "plugin.json").read_text())["authoring"]
        for method in tools_meta["tools"]:
            expected[(name, method)] = locks[name]["sha256"]
    rows = p.call("plugin.tools")["rows"]
    assert len(set(x["mcp"] for x in rows)) == len(rows)
    refs = {r["mcp"]: (r["package"], r["method"]) for r in rows}
    assert tools.keys() == refs.keys()
    assert {(r["package"], r["method"]): r["sha256"] for r in rows} == expected
    print("Discovered", len(rows), "installed methods across", len(ALL), "plugins", flush=True)
    info = dict(head=head, lock=locks, methods=refs, examples={})
    if full:
        charges.audit(p, locks, out / "charges.json")
        for name in ALL:
            info["examples"][name] = verify.examples(p, name, tools, verbose=True)
            gb.write(out / (name + ".json"), info["examples"][name])
        assert p.call("session.attach")["revision"] == head
        assert p.call("plugin.documents")["total"] == 0
    # Removing a managed package must remove precisely its live tools. Restoring
    # the graph must keep every project-specific cap and prior release hash.
    stem = "ocean"
    end = p.call("plugin.package.remove", base=head, id=stem, requestKey="release-ocean")["revision"]
    reduced = verify.tools(p)
    assert set(reduced) == {k for k, pair in refs.items() if pair[0] != stem}
    current = p.call("plugin.package.list")["lock"]
    assert current == {k: v for k, v in locks.items() if k != stem}
    undo = p.call("plugin.package.rollback", base=end, to=head,
                  allow={k: r["permissions"] for k, r in locks.items()}, requestKey="rollback")
    assert p.call("plugin.package.list")["lock"] == locks
    assert verify.tools(p) == tools
    info["restored"] = undo["revision"]
    info["removed"] = sorted(set(tools) - set(reduced))
    return info


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("folder", type=Path)
    ap.add_argument("--discovery-only", action="store_true")
    a = ap.parse_args()
    out = a.folder.resolve()
    out.mkdir(parents=True)
    with gb.sandbox() as p:
        report = check(p, out, not a.discovery_only)
        gb.write(out / "catalog.json", report)
        print("Restored", len(report["methods"]), "methods", flush=True)
