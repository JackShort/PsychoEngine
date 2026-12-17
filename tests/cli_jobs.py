"""A short-lived CLI must be able to submit work and exit without losing workers."""
import argparse
import json
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
from engine_fixture import Project


def passive(p, op, **request):
    # No job.wait or duplicate submission until completion. Both can reclaim a
    # stale lease, which would mask a worker that exited with its submitter.
    start = time.monotonic()
    receipt = p.call(op, **request)
    job = receipt["id"]
    seen = []
    while True:
        status = p.call("job.status", job=job)
        current = status["state"]
        if not seen or current != seen[-1]:
            seen.append(current)
        elapsed = time.monotonic() - start
        if current not in ("queued", "running") or elapsed > 180:
            break
        time.sleep(0.10)
    assert current == "succeeded", (op, seen, round(elapsed, 2), status.get("error"))
    assert p.call(op, **request)["id"] == job
    assert p.call("job.wait", job=job)["result"] == status["result"]
    return status["result"], dict(operation=op, states=seen, elapsed=round(elapsed, 3))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    parser.add_argument("--script-only", action="store_true")
    args = parser.parse_args()
    assert __debug__
    with tempfile.TemporaryDirectory(prefix="detached pe ") as stage:
        p = Project(SimpleNamespace(engine=args.engine, trace=args.engine, client=None), Path(stage))
        result, trace = passive(p, "script.submit", requestKey="script", input={"start": 11},
                                source="return ctx.input.start * 7")
        assert result["result"] == 77 and result["usage"]["profile"] == "background"
        checks = [trace]
        if not args.script_only:
            rev = p.call("session.attach")["revision"]
            result, trace = passive(p, "build.create", revision=rev, requestKey="build")
            assert p.call("build.verify", build=result["build"])["verified"] > 8
            checks.append(dict(trace, build=result["build"]))
        print(json.dumps(dict(passed=True, checks=checks), indent=2))


if __name__ == "__main__":
    main()
