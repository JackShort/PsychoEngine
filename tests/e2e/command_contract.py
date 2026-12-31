"""Cross-check the live command catalog with a separately built reference.

    scripts/with-env python3 tests/e2e/command_contract.py --reference /path/to/engine

The reference may also be a saved 'pe api' JSON export. No project is opened.
Check CLI, MCP discovery, individual descriptions, SDK overloads and the
change in the visible interface when plugins are removed. Command execution,
graphs and GPU output have their own workflow tests.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import unquote


def by_name(rows, key="name"):
    result = {row[key]: row for row in rows}
    assert len(result) == len(rows), f"duplicate {key}"
    return result


def delta(path, expected, actual, errors):
    if isinstance(expected, dict) and isinstance(actual, dict):
        for name in sorted(set(expected) | set(actual)):
            if name not in actual:
                errors.append(f"{path}.{name} missing")
            elif name not in expected:
                errors.append(f"{path}.{name} unexpected")
            else:
                delta(f"{path}.{name}", expected[name], actual[name], errors)
    elif path.endswith(".op.enum") and isinstance(actual, list):
        # Venom can expose additional, executable edits.
        for op in set(expected) - set(actual):
            errors.append(f"{path} lacks {op}")
    elif path.endswith(".required") and isinstance(actual, list):
        if sorted(expected) != sorted(actual):
            errors.append(f"{path} {expected!r} != {actual!r}")
    elif expected != actual:
        errors.append(f"{path} {repr(expected)[:100]} != {repr(actual)[:100]}")


def compare(reference, current):
    expected, actual = (by_name(api["commands"]) for api in (reference, current))
    issues = []
    for name, src in expected.items():
        if name not in actual:
            issues.append(f"{name} missing")
            continue
        dst = actual[name]
        for key in ("version", "grant", "effect", "inputSchema", "outputSchema", "cost", "targets", "errors"):
            value = src[key]
            if key == "targets":
                value = ["venom" if x == "psychoscript" else x for x in value]
            delta(f"{name}.{key}", value, dst.get(key), issues)
        if not dst.get("summary") or len(dst.get("examples", [])) < len(src.get("examples", [])):
            issues.append(f"{name} incomplete help")
        for example in dst.get("examples", []):
            if not isinstance(example, dict):
                issues.append(f"{name} invalid example")
                continue
            unknown = set(example) - set(dst["inputSchema"]["properties"] or {})
            if unknown:
                issues.append(f"{name} unknown example fields {sorted(unknown)}")
        if "operations" in src:
            available = by_name(dst.get("operations", []), "op")
            for op, data in by_name(src["operations"], "op").items():
                if op not in available:
                    issues.append(f"{name} lacks {op}")
                    continue
                row = available[op]
                if row.get("example", {}).get("op") != op:
                    issues.append(f"{name} missing example for {op}")
                for field, kind in data["fields"].items():
                    # A required form may also be supplied by an optional
                    # alias. Fixed length arrays retain their shape hint.
                    value = row["fields"].get(field, row["fields"].get(field + "?"))
                    if value == kind or (kind == "array" and str(value).startswith("[")):
                        continue
                    if kind.startswith("[") and str(value).startswith("[") and kind.count(",") == value.count(","):
                        continue
                    issues.append(f"{name}.{op}.{field} needs {kind}, found {value}")
    for topic in set(reference["topics"]) - set(current["topics"]):
        issues.append(f"missing guide {topic}")
    assert not issues, f"{len(issues)} contract differences\n" + "\n".join(issues[:60])
    print(f"Matched {len(expected)} command contracts and {len(reference['topics'])} guide topics. "
          f"Additional commands {sorted(actual.keys() - expected.keys())}")


def rpc(engine, env, params, queries):
    payload = "".join(json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=args)) + "\n"
                      for i, (method, args) in enumerate(queries))
    result = subprocess.run([engine, "mcp", "--direct", *params], env=env, text=True, input=payload,
                            stdout=subprocess.PIPE, check=True, timeout=240)
    rows = by_name([json.loads(line) for line in result.stdout.splitlines()], "id")
    assert set(rows) == set(range(len(queries)))
    for i, query in enumerate(queries):
        row = rows[i]
        assert "error" not in row and not row["result"].get("isError"), (query, str(row)[:400])
        yield row["result"]


def internal(engine, env, params, api):
    commands = by_name(api["commands"])
    requests = [("tools/list", {}), ("resources/list", {})]
    requests.extend(("tools/call", dict(name="describe", arguments=dict(name=name))) for name in commands)
    requests.extend(("resources/read", dict(uri="psychoengine://guide/" + topic.replace(" ", "%20")))
                    for topic in api["topics"])
    requests.append(("resources/read", dict(uri="psychoengine://sdk/types")))
    replies = rpc(engine, env, params, requests)
    tools = by_name(next(replies)["tools"])
    resources = next(replies)["resources"]
    uris = {unquote(row["uri"]) for row in resources}
    assert {"psychoengine://guide/" + t for t in api["topics"]} <= uris
    operations = api["declarations"].split("// ===== operations\n")[1]
    declared = re.findall(r"^([\w.]+) \{.*\} -> ", operations, re.M)
    assert len(set(declared)) == len(declared)
    for name, contract in commands.items():
        t = tools[name.replace(".", "_")]
        for key in ("inputSchema", "outputSchema"):
            assert t[key] == contract[key], (name, key)
            assert isinstance(t[key].get("properties"), dict), (name, key)
        assert (name in declared) == ("venom" in contract["targets"]), name
        desc = json.loads(next(replies)["content"][0]["text"])
        assert desc == contract, f"description disagrees for {name}"
    for topic in api["topics"]:
        text = next(replies)["contents"][0]["text"]
        assert text.strip(), topic
    assert next(replies)["contents"][0]["text"] == api["declarations"]
    assert next(replies, None) is None
    print(f"{' '.join(params) or 'stock'} matched {len(commands)} MCP tools, "
          f"{len(declared)} declared operations and {len(api['topics'])} guides")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=Path("target/release/engine"))
    parser.add_argument("--reference", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="pe-contract-") as tmp:
        env = dict(os.environ, ENGINE_RESIDENT="0", ENGINE_STATE=tmp)
        engine = args.engine.resolve()

        def export(bin_path, *params):
            return json.loads(subprocess.check_output([bin_path, "api", *params], env=env, timeout=120))

        ref = args.reference.resolve()
        reference = json.loads(ref.read_text()) if ref.suffix == ".json" else export(ref)
        stock = export(engine)
        compare(reference, stock)
        internal(engine, env, [], stock)
        reduced = ["--plugins=modeler"]
        smaller = export(engine, *reduced)
        internal(engine, env, reduced, smaller)
        assert stock["schema"] != smaller["schema"], "plugin selection must change the schema digest"
        assert "model" in smaller["topics"] and "fluid" not in smaller["topics"]
        visible = by_name(smaller["commands"])
        assert "model.build" in visible and "ocean.edit" not in visible
        assert "ocean.edit" not in smaller["declarations"]
        for op in ("scene.patch", "scene.plan"):
            entries = visible[op]["operations"]
            allowed = visible[op]["inputSchema"]["properties"]["ops"]["items"]["properties"]["op"]["enum"]
            assert set(allowed) == set(by_name(entries, "op"))
            assert "water.configure" not in allowed


if __name__ == "__main__":
    main()
