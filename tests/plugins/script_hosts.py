"""Use the public authoring API through the command line, MCP and detached jobs.

Run with scripts/with-env python3 tests/plugins/script_hosts.py --engine PATH.
All projects live in a disposable directory. The worker has to persist the
revision it returned so that a separate process can play it again.
"""
import json
from pathlib import Path
import subprocess
from engine_fixture import ROOT, fixture

CALC = r'''@deterministic
pub fn run(_state: str, input: str) -> Result<str,str> {
    let data = std.json.Value.parse(input) catch { _ => return .Err("expected an object") }
    let .Some(value) = data.get_view("x") else { return .Err("missing x") }
    let n = (value.as_u64() ?? 0u64) * 3u64
    .Ok("{\"answer\":$n}")
}
'''


def program(payload):
    return ('@deterministic\npub fn run(_state: str, _input: str) -> Result<str, str> {\n'
            '    .Ok(r###"' + json.dumps(payload, separators=(',', ':')) + '"###)\n}\n')


def file_run(p, text, x=14):
    filename = p.temp / "authoring.venom"
    filename.write_text(text)
    cmd = [p.binary, "run", filename, "--project", p.root, "--session", p.session, "--input", json.dumps({"x": x})]
    raw = subprocess.run(cmd, env=p.env, cwd=ROOT, capture_output=True, text=True, timeout=400)
    assert raw.returncode == 0, (raw.stdout[:500], raw.stderr[-300:])
    report = json.loads(raw.stdout)
    return json.loads(report["state"]), report


def queued(p, text, key, x=14, mcp=False, ok=True, **settings):
    invoke = p.mcp if mcp else p.call
    request = dict(source=text, requestKey=key, input={"x": x}, **settings)
    job = invoke("script.submit", **request)
    assert invoke("script.submit", **request)["id"] == job["id"]
    if mcp:
        row = invoke("job.wait", job=job["id"], timeoutMs=90000)
        if row["state"] in ("running", "queued"):
            row = p.wait_job(job["id"])
    else:
        row = p.wait_job(job["id"])
    assert row["state"] == ("succeeded" if ok else "failed"), str(row)[:900]
    return row


def check_receipt(row, task, start, calls, background):
    assert row["revision"] == start and row["task"] == task, row
    assert row["calls"] == row["callsExecuted"] == calls
    usage = row["usage"]
    assert usage["profile"] == ("background" if background else "interactive"), usage
    assert usage["maxSteps"] == usage["fuelBudget"] == (100_000_000 if background else 10_000_000)
    assert usage["heapMiB"] == (128 if background else 64)
    assert usage["timeoutMs"] == (600000 if background else 190000)
    assert 0 <= usage["elapsedMs"] <= usage["timeoutMs"] and usage["calls"] == calls, usage
    assert (usage["hostResultBytes"] > 0) == bool(calls)
    assert usage["fuelConsumed"] > 0 and usage["rolledBack"] is False
    for field in ("videos", "audios", "thumbnails", "previews", "logs"):
        assert isinstance(row[field], list)
    assert row["truncated"] is False


def check_calculation(p):
    start = p.call("session.attach")["revision"]
    for i, call in enumerate((p.call, p.mcp)):
        response = call("script.run", source=CALC, input={"x": 14 + i}, requestKey=f"calculate{i}")
        assert response["result"] == {"answer": 42 + i * 3}, response
        check_receipt(response, f"calculate{i}", start, 0, False)
        done = queued(p, CALC, f"worker{i}", 16 + i, mcp=bool(i))
        assert done["result"]["result"] == {"answer": 48 + i * 3}, done
        check_receipt(done["result"], f"worker{i}", start, 0, True)
    assert file_run(p, CALC, 19)[0] == {"answer": 57}
    print("computed values agree in file, CLI, MCP, submitted CLI and submitted MCP")


def check_rejection(p):
    source = program({"calls": [{"op": "scene.patch", "args": {"ops": [{"op": "create", "id": "transient"}]}}],
                      "continue": True})
    source = source.replace("    .Ok(", '    if _state != "{}" { return .Err("reject second step") }\n    .Ok(')
    before = p.call("session.attach")["revision"]
    p.call("script.run", source=source, requestKey="late-failure", reject="reject second step")
    assert p.call("session.attach")["revision"] == before
    p.call("script.run", source=CALC.replace("3u64", "missing_symbol"), requestKey="invalid", reject="compile")
    escaped = program({"calls": [{"op": "scene.query", "args": {"session": "wrong"}}]})
    p.call("script.run", source=escaped, requestKey="wrong-session", reject="host binds the session")
    guarded = program({"calls": [{"op": "scene.patch", "when": False, "args": {"ops": []}}],
                       "return": {"revision": "$revision"}})
    row = p.call("script.run", source=guarded, requestKey="skip")
    assert row["result"]["revision"] == before and row["callsExecuted"] == 0, row
    print("invalid code, session substitution and late failure rejected, conditional edit skipped")


def check_history(p):
    original = p.call("session.attach")["revision"]
    text = program({"logs": ["before", "after"], "calls": [
        {"op": "scene.patch", "args": {"ops": [{"op": "create", "id": name}]}}
        for name in ("first", "second")
    ] + [{"op": "script.checkpoint", "args": {"percent": 75, "data": {"part": "last"}}},
         {"op": "run.start", "args": {"revision": "$revision"}}],
        "return": {"history": ["$calls.0.revision", "$calls.1.revision"],
                   "run": "$run", "percent": "$calls.2.percent", "task": "$task"}})
    row = queued(p, text, "edit-history")["result"]
    check_receipt(row, "edit-history", original, 4, True)
    assert row["logs"] == ["before", "after"] and row["result"]["percent"] == 75
    assert row["result"]["task"] == row["task"]
    first, second = row["result"]["history"]
    assert len({original, first, second}) == 3
    assert p.call("session.attach")["revision"] == row["revisionAfter"] == second
    for rev, expected in ((original, set()), (first, {"first"}), (second, {"first", "second"})):
        rows = p.call("scene.query", revision=rev, fields=["id"])["rows"]
        assert {r["id"] for r in rows} & {"first", "second"} == expected, (rev, rows)
    p.call("run.step", run=row["result"]["run"], expectedTick=0, ticks=2, requestKey="after-publish")
    late = program({"calls": [{"op": "scene.patch", "args": {"base": original, "ops": [{"op": "create", "id": "late"}]}}]})
    race = queued(p, late, "stale-base", ok=False)
    assert "revision_conflict" in json.dumps(race), race
    invalid = program({"calls": [{"op": "script.checkpoint", "args": {"percent": 101}}]})
    assert "0..100" in json.dumps(queued(p, invalid, "bad-checkpoint", ok=False))
    assert p.call("session.attach")["revision"] == second
    print("two standalone revisions, checkpoint, resumed run and stale writer isolation passed")


def check_grants(p):
    p.session = p.call("session.open", project=str(p.root), capabilities=["read", "execute"],
                       requestKey="restricted")["session"]
    assert queued(p, CALC, "read-only")["result"]["result"]["answer"] == 42
    edit = program({"calls": [{"op": "scene.patch", "args": {"ops": [{"op": "create", "id": "forbidden"}]}}]})
    old = p.call("session.attach")["revision"]
    denial = queued(p, edit, "no-edit", ok=False)
    assert "capability_denied" in json.dumps(denial), denial
    assert p.call("session.attach")["revision"] == old
    print("background worker enforces the caller's grants")


def check_game(p, detached):
    original = p.call("session.attach")["revision"]
    text = (ROOT / "plugins/destruction/examples/use.venom").read_text()
    if detached:
        row = queued(p, text, "run-assembly")["result"]
        result = row["result"]
        check_receipt(row, "run-assembly", original, 6, True)
        head = row["revisionAfter"]
    else:
        result, row = file_run(p, text)
        head = row["revisionAfter"]
    assert result["tick"] == 60 and abs(result["height"] - 0.35005188) < 1e-7, result
    assert row["callsExecuted"] == 6, str(row)[:400]
    assert head == p.call("session.attach")["revision"] == result["revision"], (head, result)
    run = p.call("run.start", revision=result["revision"], requestKey="verify-run")["run"]
    p.call("run.step", run=run, expectedTick=0, ticks=60, requestKey="verify-step")
    played = p.call("play.inspect", run=run)["state"]
    assert played["height"] == result["height"], played
    print("persisted", "worker" if detached else "file", "game matched the 60-tick replay")


if __name__ == "__main__":
    with fixture("script-hosts") as (project, _):
        check_calculation(project)
        check_rejection(project)
        check_history(project)
        check_grants(project)
    for background in (False, True):
        with fixture("script-game") as (project, _):
            check_game(project, background)
