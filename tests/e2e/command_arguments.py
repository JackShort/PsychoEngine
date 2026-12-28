"""Exercise argument validation on the public command registry.

Run with --reference /path/to/rust/engine for a second, live implementation.
Every request here is invalid. No project, plugin worker or live session is
needed to report the argument error. Each engine gets its own empty directory.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


SAMPLE = {"string": "sample", "boolean": True, "integer": 2, "number": 1.25,
          "object": {}, "array": []}
UNKNOWN = ["zz_unrecognized", "aa_unrecognized"]  # deliberately out of order


def generic_cases(commands):
    for command in commands:
        name = command["name"]
        schema = command["inputSchema"]
        props = schema["properties"]
        required = schema["required"]
        present = {k: SAMPLE.get(props[k].get("type"), "x")
                   for k in required if k != "session"}
        session = {"session": "sample_session"} if "session" in required else {}

        def case(label, payload, expected, **outer):
            args = dict(name=name, args=payload, **session)
            args.update(outer)
            return (name, label), args, dict(expected, operation="call", ok=False)

        unknown = dict.fromkeys(UNKNOWN, False)
        wrong = dict(code="unknown_argument", field=UNKNOWN[0], name=name,
                     unknown=UNKNOWN, accepted=list(props),
                     message="Unknown argument. Check the command signature")
        yield case("unknown", dict(present, **unknown), wrong)
        missing = {k: props[k].get("type") for k in present}
        if missing:
            yield case("missing", unknown, dict(code="missing_argument",
                       field=next(iter(missing)), missing=missing, name=name,
                       unknown=UNKNOWN, message=f"{name} needs {', '.join(missing)}. See describe for an example"))
        if session:
            yield case("session", present, dict(code="invalid_request",
                       message="expected a nonempty string for session"), session="")
        for key, field in props.items():
            kind = field.get("type")
            if key == "session" or kind not in SAMPLE:
                continue
            invalid = [None]
            if kind == "integer":
                invalid.extend([-1, 2.5, 2**64])
            else:
                invalid.append(0 if kind != "number" else "1.0")
            for i, bad in enumerate(invalid):
                yield case(f"{key}/{i}", {**present, key: bad},
                           dict(code="bad_type", field=key, expected=kind,
                                message="Argument has the wrong type"))
        if command["effect"] in {"edit", "checkout"} and "requestKey" not in required:
            yield case("no-key", present, dict(code="request_key_required",
                       message="Provide a unique requestKey. Reuse it for the identical retry"))
        if "requestKey" in props:
            yield case("duplicate-key", dict(present, requestKey="explicit", key="alias"),
                       dict(code="invalid_request", message="duplicate request key"))


def cases(commands):
    for key, payload, expected in generic_cases(commands):
        yield key, "call", payload, expected
        # Named MCP tools receive the same session in the flat parameter
        # object. Report the advertised tool name on failure.
        if key[1] == "session":
            continue
        direct = key[0].replace(".", "_")
        args = payload["args"].copy()
        if "session" in payload:
            args["session"] = payload["session"]
        yield (direct, key[1]), direct, args, dict(expected, operation=direct)
    for command in commands:
        direct = command["name"].replace(".", "_")
        for bad in [None, [], "not an object"]:
            yield (direct, "payload"), direct, bad, dict(
                code="bad_arguments", ok=False, operation=direct, message="Expected a JSON object")
    for args in [None, [], {"extra": 1, "name": "scene.patch", "args": {}}]:
        yield ("call", "extra"), "call", args, dict(
            code="invalid_request", ok=False, operation="call", message="unexpected call argument")
    for inner in [None, [], {"session": "nested"}]:
        yield ("call", "payload"), "call", dict(name="scene.patch", args=inner), dict(
            code="invalid_request", ok=False, operation="call",
            message="pass args as an object and session on the call")


def invoke(binary, argv, tmp, data=None):
    env = dict(os.environ, ENGINE_STATE=str(tmp / "state"), ENGINE_RESIDENT="0")
    process = subprocess.run([binary, *argv], input=data, stdout=subprocess.PIPE,
                             text=True, env=env, cwd=tmp, timeout=300, check=True)
    return process.stdout


def run(binary, tests):
    with tempfile.TemporaryDirectory(prefix="pe-arguments-") as tmp:
        for start in range(0, len(tests), 256):
            batch = tests[start:start + 256]
            data = "".join(json.dumps(dict(jsonrpc="2.0", id=i, method="tools/call",
                           params=dict(name=tool, arguments=args))) + "\n"
                           for i, (_, tool, args, _) in enumerate(batch))
            raw = invoke(binary, ["mcp", "--direct"], Path(tmp), data)
            replies = [json.loads(line) for line in raw.splitlines()]
            rows = {row["id"]: row for row in replies if "id" in row}
            assert set(rows) == set(range(len(batch))), (start, len(rows))
            for i, (key, _, _, expected) in enumerate(batch):
                result = rows[i].get("result", {})
                if not result.get("isError"):
                    yield key, expected, rows[i]
                    continue
                actual = json.loads(result["content"][0]["text"])
                # The Venom SDK also groups the same diagnostic fields.
                detail = actual.pop("detail", {})
                if not isinstance(detail, dict) or any(actual.get(k) != v for k, v in detail.items()):
                    actual["detail"] = detail
                if actual != expected:
                    yield key, expected, actual


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=Path("target/release/engine"))
    parser.add_argument("--reference", type=Path)
    args = parser.parse_args()
    engines = [args.engine.resolve()]
    if args.reference:
        engines.insert(0, args.reference.resolve())
    with tempfile.TemporaryDirectory(prefix="pe-signature-") as tmp:
        commands = json.loads(invoke(engines[0], ["api"], Path(tmp)))["commands"]
    tests = list(cases(commands))
    assert len(tests) > len(commands) * 3
    bad = 0
    for engine in engines:
        errors = list(run(engine, tests))
        print(f"{engine.name} checked {len(tests)} invalid calls across {len(commands)} commands. "
              f"{len(errors)} different diagnostics.")
        for key, expected, actual in errors[:16]:
            print(key, "expected", str(expected)[:280], "received", str(actual)[:280])
        bad += len(errors)
    assert not bad, f"{bad} argument validation mismatches"


if __name__ == "__main__":
    main()
