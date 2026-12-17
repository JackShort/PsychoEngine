"""Public SDK lifecycle, command rollback and exported player replay checks."""
import hashlib
import json
from types import SimpleNamespace

from engine_fixture import Project, ROOT, fixture


SOURCE = (ROOT / "tests/fixtures/lifecycle.psy").read_text()
END = 10


def sha(data):
    return hashlib.sha256(data).hexdigest()


def events(p, run):
    page = p.call("run.events", run=run, limit=250)
    assert not page["truncated"]
    for index, event in enumerate(page["rows"], 1):
        assert event.pop("sequence") == index
    return page["rows"]


def rejected_tick(p, action, reason):
    start = p.call("run.start", requestKey="start-" + action)
    run = start["run"]
    opening = events(p, run)
    command = dict(id=action, action="input", input={action: 1})
    p.call("run.input", run=run, expectedTick=0, command=command, requestKey="press-" + action)
    failed = p.call("run.step", run=run, expectedTick=0, requestKey="fail-" + action)
    assert failed["tick"] == 0 and failed["digest"] == start["digest"], failed
    assert reason in failed["failure"]["message"], failed
    assert events(p, run) == opening
    return failed["failure"]["message"]


def binding_checks(p, run, tick):
    # Include the MCP caller independently of CLI and Psychoscript.
    read = p.mcp if tick == 1 else p.call
    bindings = read("play.bindings", run=run, limit=100)
    rows = {r["owner"]: r for r in bindings["rows"]}
    assert bindings["tick"] == tick
    if tick == 1:
        assert "sig00/receive" not in rows and "first/unit" not in rows
        assert rows["beta/unit"]["timers"][0]["due"] == 2
        for i, code in enumerate([11, 12, 13], 1):
            row = rows[f"sig{i:02d}/receive"]
            assert not row["active"] and row["state"]["calls"] == 0
            assert [msg["data"] for msg in row["pending"]] == [code]
    elif tick == 7:
        timer, = rows["sig03/receive"]["timers"]
        assert timer["key"] == "late" and timer["due"] == 10 and timer["interval"] == 8
    elif tick == 8:
        assert "sig03/receive" not in rows
        assert bindings["world"]["timers"][0]["due"] == 9
    elif tick == END:
        receivers = [r for r in rows.values() if r["module"] == "mailbox"]
        assert len(receivers) == 14
        assert all(r["state"]["calls"] == 1 and not r["pending"] and not r["timers"]
                   for r in receivers)
        assert not bindings["world"]["timers"]


def verify_final(p, run, journal):
    def rows(kind):
        return [(e["tick"], json.loads(e["detail"])) for e in journal if e["kind"] == kind]

    phases = {}
    for tick, item in rows("game.phase"):
        phases.setdefault(item["id"], []).append([tick, item["phase"]])
    assert phases == {
        "first": [[1, "enabled"], [1, "disabled"], [1, "destroyed"]],
        "last": [[1, "enabled"], [2, "disabled"], [2, "destroyed"]],
        "alpha": [[1, "enabled"]],
        "beta": [[1, "enabled"], [4, "disabled"], [5, "enabled"]],
    }, phases
    state = p.call("play.inspect", run=run)["state"]
    assert not state["visibleDuringSpawn"] and state["oldIsStale"] and state["newIsLive"]
    assert state["reused"]
    for before, after, slot in [("old", "fresh", "sig00"), ("collected", "refilled", "sig03")]:
        assert state[before]["id"] == slot and state[before]["generation"] == 1
        assert state[after] == dict(state[before], generation=2)
    assert rows("game.retired") == [(8, state["collected"])]
    assert len(rows("game.appeared")) == 15
    assert not any(h == state["old"] for _, h in rows("game.appeared"))
    expected = [
        (2, "sig01", 1, 11), (2, "sig02", 1, 12), (2, "sig03", 1, 13),
        (3, "sig00", 2, 20), (3, "sig04", 1, 21), (3, "sig05", 1, 22),
        (4, "sig06", 1, 31), (4, "sig07", 1, 32),
        (5, "sig08", 1, 41), (5, "sig09", 1, 42),
        (6, "sig10", 1, 51), (6, "sig11", 1, 52),
        (7, "sig12", 1, 61), (7, "sig13", 1, 62), (10, "sig03", 2, 90)
    ]
    actual = [(t, d["id"], d["generation"], d["value"]) for t, d in rows("game.delivered")]
    assert actual == expected, actual
    actors = p.call("play.actors", run=run, fields=["components", "handle"], limit=100)["rows"]
    by_slot = {a["id"]: a for a in actors}
    for slot, (generation, value) in {s: (g, v) for _, s, g, v in expected}.items():
        assert by_slot[slot]["handle"]["generation"] == generation
        assert by_slot[slot]["components"]["Parcel"] == dict(sent=value, received=value)
    return dict(phases=phases, deliveries=actual, generations=state)


def verify(p, batch, browser):
    patch = p.call("script.run", source=SOURCE, input=dict(batch=batch), requestKey="install")
    revision = patch["result"]["revision"]
    start = p.call("run.start", revision=revision, requestKey="play")
    run = start["run"]
    for tick, held in [(8, {"collect": 1}), (9, {})]:
        cmd = dict(id=f"input{tick}", tick=tick, action="input", input=held)
        p.call("run.input", run=run, expectedTick=0, command=cmd, requestKey=cmd["id"])
    marks = {0: start["digest"]}
    saves = {}
    for tick in range(1, END + 1):
        step = p.call("run.step", run=run, expectedTick=tick-1, requestKey=f"t{tick}")
        assert step["tick"] == tick and not step.get("error"), step
        marks[tick] = step["digest"]
        if tick in (1, 7, 8, END):
            binding_checks(p, run, tick)
        if tick in (1, 8):
            snap = p.call("run.snapshot", run=run, expectedTick=tick, requestKey=f"save{tick}")
            saves[tick] = snap["snapshot"]
    journal = events(p, run)
    checks = verify_final(p, run, journal)
    for tick, snapshot in saves.items():
        saved = p.call("run.restore", run=run, expectedTick=END, snapshot=snapshot,
                       requestKey=f"load{tick}")
        assert saved["tick"] == tick and saved["digest"] == marks[tick]
        binding_checks(p, run, tick)
        after = p.call("run.step", run=run, expectedTick=tick, ticks=END-tick,
                       requestKey=f"resume{tick}")
        assert after["digest"] == marks[END] and events(p, run) == journal
    recording = p.call("run.recording", run=run)["recording"]
    assert recording["digest"] == marks[END] and len(recording["inputs"]) == 2
    rejected = {k: rejected_tick(p, k, why) for k, why in [
        ("duplicate", "duplicate retirement"), ("foreign", "no control over beta")]}
    report = dict(revision=revision, simulation=recording["simulation"], marks=marks,
                  nativeRestored=list(saves), rejected=rejected, eventCount=len(journal),
                  eventSha256=sha(json.dumps(journal, sort_keys=True).encode()))
    if p.client:
        base = p.export(revision)
        path = p.temp / "recording.json"
        path.write_text(json.dumps(recording))
        report.update(build=p.build, player=sha((base / "player_bg.wasm").read_bytes()),
                      program=sha((base / "orders.psbc").read_bytes()))
        report["wasm"] = json.loads(p.node("navigation_sdk.mjs", base, path, json.dumps(marks)))
        if browser:
            timeline = p.temp / "timeline.json"
            timeline.write_text(json.dumps(dict(recording=recording, marks=marks, events=journal)))
            report["browser"] = json.loads(p.node("lifecycle.mjs", base, timeline, p.dist))
            assert report["browser"]["standalone"]["build"] == p.build
    return report, checks, journal


def test(p, browser):
    digest = sha(p.binary.read_bytes())
    args = SimpleNamespace(engine=p.binary, trace=p.trace, client=p.client)
    second = p.temp / "second"
    second.mkdir()
    other = Project(args, second)
    serial, observed, journal = verify(p, False, browser)
    batch, comparison, second_journal = verify(other, True, browser)
    assert serial["marks"] == batch["marks"]
    assert serial["simulation"] != batch["simulation"]
    assert journal == second_journal and observed == comparison
    assert digest == sha(p.binary.read_bytes())
    return dict(host=digest, fixture=sha(SOURCE.encode()), serial=serial, batch=batch,
                sameStates=True, sameEvents=True, **observed)


if __name__ == "__main__":
    with fixture("lifecycle") as (project, use_browser):
        print(json.dumps(test(project, use_browser), indent=2))
