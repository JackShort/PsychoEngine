"""Replay the compiled destruction example over both resident protocols.

Run scripts/with-env python3 tests/plugins/script_transport.py --engine PATH.
The subprocesses use private sockets and projects, and exit before replay
through an independent CLI with its own database connection.
"""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from engine_fixture import ROOT, fixture
from script_hosts import CALC, check_receipt


def request(path, message):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(300)
        client.connect(str(path))
        client.sendall(json.dumps(message, separators=(",", ":")).encode() + b"\n")
        with client.makefile("rb") as reader:
            data = reader.readline()
        assert data, "service closed the request before sending its response"
        return json.loads(data)


def envelope(p, tag, name, args):
    return dict(api=1, actor="local", id=tag, op=name, state=p.env["ENGINE_STATE"], args=args)


@contextmanager
def service(p, mode):
    with tempfile.TemporaryDirectory(prefix="pe-transport-", dir="/tmp") as folder:
        path = Path(folder, "service.sock")
        args = [mode, path] if mode == "__resident" else [mode, "--socket", path, "--project", p.root]
        with tempfile.TemporaryFile() as log:
            proc = subprocess.Popen([p.binary, *args], env=p.env, cwd=ROOT, stdout=log, stderr=log)
            try:
                end = time.monotonic() + 30
                while not path.is_socket():
                    if proc.poll() is not None or time.monotonic() > end:
                        log.seek(0)
                        raise AssertionError(log.read()[-1800:])
                    time.sleep(0.03)
                yield path
            finally:
                if proc.poll() is None:
                    try:
                        request(path, envelope(p, 100, "daemon.shutdown", {}))
                        proc.wait(10)
                    except (OSError, AssertionError, subprocess.TimeoutExpired):
                        proc.terminate()
                        try:
                            proc.wait(5)
                        except subprocess.TimeoutExpired:
                            proc.kill()
                            proc.wait()


def mcp_message(p, key, index, generic):
    args = dict(source=CALC, input={"x": 14 + index}, requestKey=key)
    tool = (dict(name="call", arguments=dict(session=p.session, name="script.run", args=args))
            if generic else dict(name="script_run", arguments=dict(session=p.session, **args)))
    return dict(jsonrpc="2.0", id=index, method="tools/call", params=tool)


def batch(p, key):
    return [mcp_message(p, key + "-direct", 1, False), dict(jsonrpc="2.0", method="notifications/initialized"),
            mcp_message(p, key + "-generic", 2, True)]


def verify_batch(replies):
    assert [item["id"] for item in replies] == [1, 2], str(replies)[:500]
    for item in replies:
        reply = item["result"]
        assert not reply.get("isError"), str(reply)[:500]
        assert reply["structuredContent"]["result"] == {"answer": (14 + item["id"]) * 3}, reply


def check_stdio(p):
    raw = subprocess.run([p.binary, "mcp", "--tools", "script"], input=json.dumps(batch(p, "stdio")) + "\n",
                         capture_output=True, text=True, cwd=ROOT, env=p.env, timeout=300)
    assert not raw.returncode, raw.stderr[-900:]
    verify_batch(json.loads(raw.stdout))
    print("stdio direct and generic tool batch executed both compiled scripts in order")


def run(p, mode):
    original = p.call("session.attach")["revision"]
    text = (ROOT / "plugins/destruction/examples/use.venom").read_text()
    task = "assembly-transport"
    args = dict(session=p.session, byHand=True, source=text, requestKey=task)
    start = int(time.time())
    with service(p, mode) as path:
        def call(tag, name, **payload):
            raw = request(path, envelope(p, tag, name, dict(session=p.session, byHand=True, **payload)))
            assert raw.get("id") == tag and "error" not in raw, (name, str(raw)[:800])
            return raw["result"]
        if mode == "serve":
            invalid = request(path, dict(envelope(p, 0, "script.run", args), api=0))
            assert "invalid_request" in str(invalid.get("error")), str(invalid)[:300]
            verify_batch(request(path, batch(p, "serve")))
        row = call(1, "script.run", source=text, requestKey=task)
        result = row["result"]
        check_receipt(row, task, original, 6, False)
        assert start <= row["receipt"]["created"] <= int(time.time()), row["receipt"]
        assert result["tick"] == 60 and abs(result["height"] - 0.35005188) < 1e-7, result
        retry = request(path, envelope(p, 2, "daemon.cli", {"argv": ["script.run", json.dumps(args)]}))
        assert retry["result"]["exitCode"] == 0 and retry["result"]["json"] == row, str(retry)[:650]
        run_id = call(3, "run.start", revision=result["revision"], requestKey="verify-run")["run"]
        stepped = call(4, "run.step", run=run_id, expectedTick=0, ticks=60, requestKey="verify-step")
        assert call(5, "play.inspect", run=run_id)["state"]["height"] == result["height"]
    assert p.call("session.attach")["revision"] == result["revision"] == row["revisionAfter"]
    assert p.call("script.run", source=text, requestKey=task) == row
    replay = p.call("run.start", revision=result["revision"], requestKey="replay-run")["run"]
    final = p.call("run.step", run=replay, expectedTick=0, ticks=60, requestKey="replay-step")
    assert final["digest"] == stepped["digest"], (final["digest"], stepped["digest"])
    print(mode, "preserved the compiled game, receipt, revision and full replay digest", final["digest"])


if __name__ == "__main__":
    if not hasattr(socket, "AF_UNIX") or os.name != "posix":
        raise SystemExit("This transport check needs Unix domain sockets")
    with fixture("script-stdio") as (project, _):
        check_stdio(project)
    for protocol in ("serve", "__resident"):
        with fixture("script-transport") as (project, _):
            run(project, protocol)
