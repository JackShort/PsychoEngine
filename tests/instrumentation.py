"""Profile a new blank project through public PS, CLI and MCP."""
import hashlib
import json
from math import isclose
import os
from pathlib import Path
import platform

from engine_fixture import ROOT, fixture


def verify_trace(result, owner=None):
    trace = result["trace"]
    events = trace["traceEvents"]
    assert trace["metadata"]["digest"] == result["digest"]
    assert trace["metadata"]["selection"] == result["selection"]
    lookup = {}
    for event in events:
        assert event["ts"] >= 0
        if event["ph"] != "X":
            continue
        assert event["dur"] >= 0
        if event["cat"] != "script":
            assert event["args"]["shared"]
            continue
        args = event["args"]
        if args["parent"] is not None:
            parent = lookup[args["call"], args["parent"]]
            assert parent["ts"] <= event["ts"]
            assert event["ts"] + event["dur"] <= parent["ts"] + parent["dur"]
        assert args["contextOnly"] == bool(owner and args["owner"] != owner)
        lookup[args["call"], args["id"]] = event
    assert lookup and {"C", "X", "M"} <= {e["ph"] for e in events}
    if not owner:
        assert any(e["ph"] == "i" and e["args"]["value"] == "burst" for e in events)
    return len(events)


def inspect(p, case):
    run = case["run"]
    record = p.call("run.recording", run=run)
    default = p.call("run.profile", run=run)
    assert default["window"] == 4096 and "selection" not in default
    assert "fault" not in default
    vm = default["vmMemory"]
    assert vm["estimated"] and vm["shared"] and vm["retained"] > 0
    assert sum(vm["categories"].values()) == vm["allocated"]
    assert default["digest"] == case["digest"] == record["recording"]["digest"]
    assert default["recording"] == record["recording"]["integrity"]
    assert all(r["samples"] == r["invocations"] == 48 for r in default["rows"])
    assert all(r["scriptMs"]["p99"] >= r["scriptMs"]["p50"] for r in default["rows"])
    assert next(r["rows"] for r in default["rows"] if r["module"] == "traffic") == 96
    result = p.call("run.profile", run=run, spike="gauge.world.visits", radius=4, pairs=8, trace=True, limit=512)
    assert result["digest"] == default["digest"]
    assert result["selection"]["spike"] == case["spike"]
    assert result["selection"]["ticks"] == 9
    assert not result["selection"]["clipped"]
    assert result["selection"]["center"] == 24
    assert result["telemetry"]["next"] is None
    assert result["telemetry"]["dropped"] == result["telemetry"]["expired"] == 0
    assert result["tracked"]["track.world.operation"]["value"] == "steady"
    metrics = result["metrics"]
    assert metrics["counter.world.buckets"]["delta"] == 18
    assert metrics["counter.world.buckets"]["unit"] == "bins"
    assert metrics["gauge.world.visits"]["max"] == 6000
    assert metrics["span.traffic.group"]["count"] == 9
    assert metrics["span.traffic.move"]["count"] == 18
    assert metrics["input.traffic"]["min"] > 0
    assert metrics["host.traffic"]["unit"] == "ms"
    assert metrics["module.traffic"]["count"] == 9
    assert metrics["selfModule.traffic"]["count"] == 9
    for k in ["cpu.physics", "cpu.script", "cpu.navigation", "cpu.tick", "cpu.perception",
              "observer.telemetry.traffic", "self.world.sample", "span.world.burst"]:
        assert metrics[k]["count"] == 9
        assert metrics[k]["variance"] >= 0 and metrics[k]["p95AbsoluteStep"] >= 0
    for i, sample in enumerate(result["samples"]):
        assert sample["tick"] == 20+i
        cpu = sample["values"]
        assert isclose(cpu["cpu.tick"], sum(x for k, x in cpu.items() if k != "cpu.tick"), abs_tol=1e-8)
    marks = result["telemetry"]["rows"]
    for row in marks:
        if row["kind"] == "module":
            assert row["costs"]["instructionBudget"] > 0
            costs = row["costs"]
            assert costs["heapGrowthBytes"] == max(0, costs["heapAfterBytes"] - costs["heapBeforeBytes"])
            if row["module"] == "traffic":
                assert row["owner"] == "batch" and row["shared"]
                assert row["costs"]["commands"] == 2
            if row["module"] == "sensor":
                assert row["owner"] == "probe/drive" and not row["shared"]
        if row["kind"] in ("module", "span"):
            nested = sum(c["value"] for c in marks if c["kind"] == "span" and
                         c["call"] == row["call"] and c["parent"] == row["id"])
            assert isclose(row["value"], row["selfMs"] + nested, abs_tol=1e-8)
    events = verify_trace(result)
    overhead = result["overhead"]
    assert overhead["timedTicks"] == 144
    assert [x["order"] for x in overhead["rows"]] == ["AB", "BA"]*4
    assert overhead["parity"]["digest"] != case["digest"]
    assert overhead["delta"]["count"] == 8
    for arm in overhead["rows"]:
        assert isclose(arm["deltaPerTick"], (arm["instrumentedMs"]-arm["plainMs"])/9)
    own = p.mcp("run.profile", run=run, owner="east/drive", center=24, radius=1, trace=True)
    assert own["metrics"]["span.traffic.move"]["count"] == 3
    assert "module.traffic" not in own["metrics"]
    assert {r["owner"] for r in own["telemetry"]["rows"]} == {"east/drive"}
    assert verify_trace(own, "east/drive") < events
    timed = p.call("run.profile", run=run, spike="span.world.burst", radius=2, limit=4)
    assert timed["selection"]["spike"]["value"] == timed["metrics"]["span.world.burst"]["max"]
    assert timed["telemetry"]["next"] == 4
    assert p.call("run.recording", run=run) == record
    for query, reason in [
        (dict(spike="counter.world.missing"), "No retained numeric samples"),
        (dict(spike="track.world.operation"), "No retained numeric samples"),
        (dict(owner="ghost/drive"), "No retained marks"),
        (dict(spike="cpu.tick", center=24), "Select center or spike"),
        (dict(center=49), "retained center"),
        (dict(radius=121), "radius"),
        (dict(pairs=3), "even number"),
    ]:
        p.call("run.profile", run=run, reject=reason, **query)
    # A cursor that was rewound must not profile a previously visited future.
    rewind = p.call("run.seek", run=run, expectedTick=48, tick=28, requestKey="cursor")
    viewed = p.call("run.profile", run=run, center=28, radius=3, limit=512)
    assert viewed["selection"]["clipped"] and viewed["selection"]["newest"] == 28
    assert viewed["digest"] == rewind["digest"] == overhead["parity"]["digest"]
    assert all(r["invocations"] == 28 for r in viewed["rows"])
    assert max(r["tick"] for r in viewed["telemetry"]["rows"]) == 28
    assert p.call("run.seek", run=run, expectedTick=28, tick=48, requestKey="resume")["digest"] == case["digest"]
    return result, record["recording"], timed["selection"]["spike"]


def compare(p, case, before, ledger):
    """Change only the deliberate work and preserve the authoritative route."""
    source = p.call("script.read", id="game", revision=case["revision"])["source"]
    after = source.replace("f.tick===24?6000:2", "2")
    assert after != source
    revision = p.call("scene.patch", base=case["revision"], requestKey="reduce",
                      ops=[dict(op="script.set", id="game", source=after)])["revision"]
    run = p.call("run.start", revision=revision, seat=ledger["seat"],
                 seed=ledger["seed"], requestKey="after")["run"]
    for command in ledger["inputs"]:
        p.call("run.input", run=run, expectedTick=0, command=command, requestKey="again-"+command["id"])
    end = p.call("run.step", run=run, expectedTick=0, ticks=ledger["ticks"], requestKey="replay")
    right = p.call("run.profile", run=run, center=24, radius=4, limit=512)
    assert before["digest"] == right["digest"] == end["digest"]
    assert before["inputDigest"] == right["inputDigest"]
    assert before["revision"] != right["revision"] and before["simulation"] != right["simulation"]
    assert before["profile"] == right["profile"]
    assert right["metrics"]["gauge.world.visits"]["max"] == 2
    assert p.call("run.events", run=run)["rows"] == p.call("run.events", run=case["run"])["rows"]
    def side(item):
        rows = item["telemetry"]["rows"]
        burst = next(r for r in rows if r["kind"] == "span" and r["name"] == "burst" and r["tick"] == 24)
        return dict(revision=item["revision"], simulation=item["simulation"], duration=burst["value"],
                    visits=item["metrics"]["gauge.world.visits"]["max"], timing=item["metrics"]["span.world.burst"])
    return dict(before=side(before), after=side(right), digest=end["digest"], inputDigest=right["inputDigest"])


def inspect_failure(p, case, ledger):
    """Failed state validation, command ownership and VM work-limit attempts."""
    results = {}
    trigger = "if(c.tick===49)"
    for stage, source in [
        ("state", "c.state=3"),
        ("command", trigger + 'c.write(c.me,"Transform",{translation:[9,9,9]})'),
        ("handler", trigger + "{let n=0;for(let i=0;i<500000;i++)n+=i;c.track('count',n)}"),
    ]:
        base = p.call("session.attach")["revision"]
        code = "return {onTick(c){" + source + "}}"
        revision = p.call("scene.patch", base=base, requestKey="install-"+stage,
                          ops=[dict(op="script.set", id="meter", source=code)])["revision"]
        fresh = p.call("run.start", revision=revision, seed=ledger["seed"], seat=ledger["seat"],
                       requestKey="begin-"+stage)
        run = fresh["run"]
        at, expected = (0, fresh["digest"]) if stage == "state" else (48, case["digest"])
        for cmd in ledger["inputs"]:
            p.call("run.input", run=run, command=cmd, expectedTick=0, requestKey=stage+cmd["id"])
        paused = p.call("run.step", run=run, ticks=at+1, expectedTick=0, requestKey="trip-"+stage)
        assert paused["error"] and paused["tick"] == at
        assert paused["digest"] == expected
        saved = p.call("run.recording", run=run)
        args = dict(center=47, radius=1, pairs=2) if at else {}
        result = p.call("run.profile", run=run, **args)
        assert "fault" in result
        fault = result["fault"]
        assert fault["tick"] == at+1 and not fault["committed"] and fault["reproduced"]
        assert fault["message"] == paused["error"]
        assert fault["prefixDigest"] == expected
        rejection = fault["rejection"]
        assert rejection["owner"] == "probe/drive" and rejection["module"] == "sensor"
        assert rejection["stage"] == stage and rejection["script"] == "meter"
        assert next(r for r in fault["rows"] if r["module"] == "sensor")["rejected"] == 1
        assert all(r["invocations"] == at and r["rejected"] == 0 for r in result["rows"])
        if at:
            assert result["overhead"]["parity"]["digest"] == expected
        if stage == "state":
            assert "expected object" in fault["message"] and result["rows"] == []
        elif stage == "command":
            assert rejection["command"] == dict(op="write", index=0, target="probe", key="Transform")
            assert "missing write capability" in fault["message"]
        else:
            assert rejection["instructionBudget"] > 0 and "Step" in fault["message"]
        assert p.call("run.recording", run=run) == saved
        repeat = p.call("run.step", run=run, expectedTick=at, ticks=1, requestKey="repeat-"+stage)
        assert repeat["digest"] == expected and repeat["error"] == paused["error"]
        results[stage] = rejection
    return results


def main(p, browser):
    source = (ROOT / "tests/instrumentation.psy").read_text()
    case = p.call("script.run", source=source, requestKey="observe")["result"]
    result, ledger, timed = inspect(p, case)
    summary = dict(sha256=hashlib.sha256(p.binary.read_bytes()).hexdigest(), os=platform.platform(),
                   revision=case["revision"], digest=case["digest"], inputDigest=result["inputDigest"],
                   timedSpike=timed, traceEvents=len(result["trace"]["traceEvents"]),
                   pairs=result["overhead"]["pairs"], delta=result["overhead"]["delta"])
    if p.client:
        base = p.export(case["revision"])
        record = p.temp/"recording.json"
        record.write_text(json.dumps(ledger))
        summary["wasm"] = json.loads(p.node("instrumentation.mjs", base, record,
                                           "browser" if browser else "node"))
        assert summary["wasm"]["digest"] == case["digest"]
    summary["comparison"] = compare(p, case, result, ledger)
    summary["failures"] = inspect_failure(p, case, ledger)
    folder = os.environ.get("INSTRUMENTATION_REPORT")
    if folder:
        out = Path(folder)
        out.mkdir(exist_ok=True, parents=True)
        (out/"trace.json").write_text(json.dumps(result.pop("trace")))
        (out/"profile.json").write_text(json.dumps(result))
        (out/"checked.json").write_text(json.dumps(summary, indent=2))
    print(json.dumps(summary))


if __name__ == "__main__":
    with fixture("instrumentation") as (project, browser):
        main(project, browser)
