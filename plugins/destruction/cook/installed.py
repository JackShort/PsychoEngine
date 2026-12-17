"""Install, author and play a Destruction document in one new project."""
import argparse
import re
from pathlib import Path
import sys
import json
from comparison import ROOT, TOOLS, run, check, suite

sys.path.insert(0, str(TOOLS / "cookguest"))
from verify import examples, release, artifact, cook, hashes, close
from session import AUTHOR, gb, assemble, start, stop, route, bodies, verify_owners

NAME = "destruction"
HERE = ROOT / "cook"


def parity(p, lock):
    """Compare public results against an independent procedural geometry path."""
    result = {}
    for key, source in suite().items():
        invocation = cook(p, NAME, lock, "compile", {"source": source}, "pair-" + key)
        ref = run("compile", source=source)
        assert hashes(invocation) == ref["hashes"], key
        delivered = {k: artifact(p, invocation, k) for k in invocation["files"]}
        assert close(delivered, ref["files"]), key
        measured = check(delivered)
        proof = p.call("plugin.run", id=NAME, case=delivered["probe"])["report"]
        inspect = proof["methods"][0]["result"]
        assert proof["tick"] == 1 and inspect["available"]
        assert inspect["revision"] == invocation["report"]["revision"]
        result[key] = dict(numericFields=measured[1], maximumError=measured[2],
                           tick=proof["tick"], costs=invocation["cost"],
                           hashes=hashes(invocation), info=inspect)
        print(key, "matched", measured[1], "numeric values", flush=True)
    return result


def author(p, head, lock):
    def documents():
        data = p.call("plugin.documents", id=NAME)
        rows = data["rows"]
        assert len(rows) == data["total"] <= 1
        if rows:
            assert rows[0]["installed"] and rows[0]["release"] == lock
            return rows[0]
    assert not documents()
    ps = p.call("script.run", source=(HERE / "proposal.psy").read_text(),
                requestKey="propose")["result"]
    proposal = ps["save"]
    assert ps["review"]["dryRun"] and ps["review"]["base"] == head
    assert not documents()
    applied = p.call("plugin.apply", **proposal, requestKey="publish-arch")
    one = documents()
    assert one["digest"] == ps["report"]["hash"]
    before = one["digest"]
    code = re.search(r"~~~js\n(.*?)\n~~~", (HERE / "README.md").read_text(), re.S)[1]
    cut = p.call("script.run", source=code, requestKey="readme-projection")["result"]
    assert cut["digest"] == before
    assert not cut["missing"] and not cut["support"]["attached"]
    assert [sorted(c["members"]) for c in cut["components"]] == [["foot"], ["middle", "tip"]]
    files = [dict(id="source", document="arch", sha256=before)]
    edit = dict(expected=before, ops=[
        dict(op="test", path="/material", value="brick"),
        dict(op="add", path="/pieces/2/material", value="concrete"),
        dict(op="add", path="/cosmeticPieces", value=160)])
    cook(p, NAME, "0" * 64, "create", {}, "bad-lock", reject="review the exact release")
    p.call("plugin.apply", **dict(proposal, base=applied["revision"]),
           requestKey="old-creation", reject="stale authoring result")
    cook(p, NAME, lock, "edit", dict(edit, expected="0" * 64), "bad-source",
         files=files, reject="package reported:")
    invalid = dict(edit, ops=edit["ops"] + [dict(op="remove", path="/missing")])
    cook(p, NAME, lock, "edit", invalid, "bad-op", files=files, reject="package reported:")
    assert documents() == one
    result = cook(p, NAME, lock, "edit", edit, "edit-arch", files=files)
    assert result == cook(p, NAME, lock, "edit", edit, "edit-arch", files=files)
    plan = dict(id=NAME, base=applied["revision"], document="arch",
                invocation=result["invocation"]["id"], source=result["files"]["source"]["id"])
    p.call("plugin.apply", **plan, expected="0" * 64, requestKey="old-source",
           reject="previous document digest")
    plan["expected"] = before
    assert p.call("plugin.apply", **plan, dryRun=True)["changes"] > 0
    assert documents() == one
    saved = p.call("plugin.apply", **plan, requestKey="commit-arch")
    updated = documents()["digest"]
    assert updated == result["report"]["hash"] != before
    later = p.call("script.run", source=code, requestKey="readme-revised")["result"]
    assert later == dict(cut, digest=updated), later
    ref = [dict(id="source", document="arch", sha256=updated)]
    trial = cook(p, NAME, lock, "validate", {}, "validate-arch", files=ref)
    assert trial["report"]["ok"] and trial["revision"] == saved["revision"]
    build = cook(p, NAME, lock, "compile", {"expected": updated}, "prepare-arch", files=ref)
    assert build["report"]["hash"] == updated == hashes(build)["source"]
    summary = dict(document="arch", original=before, final=updated, release=lock,
                   guarded=True, dryRuns=2, retryMatched=True, artifacts=hashes(build),
                   refusals=["release", "stale invocation", "source digest", "trailing op", "prior digest"])
    return build, summary
def mount(p, build, projection):
    b = artifact(p, build, "binding")
    cfg = b["controller"]
    assert b["source"] == build["report"]["hash"] and cfg["target"] == "lintel"
    schedule = {}
    for tick, request, key in [(7, 1, "east"), (8, 1, "east"), (16, 2, "tip")]:
        args = dict(group=cfg["groups"][key], request=request, cause=15 + request)
        schedule[tick] = [["request" + str(tick), "detach", args]]
    script = "\n".join([
        "const collection=" + json.dumps(cfg, separators=(",", ":")),
        "const schedule=" + json.dumps(schedule, separators=(",", ":")),
        (AUTHOR / "runtime.psy").read_text(), (AUTHOR / "trial.psy").read_text()])
    source = "\n".join([x.read_text() for x in (
        p.binary.parent / "examples/programs/lib/scene.psy", AUTHOR / "create.psy", HERE / "mount.psy")])
    result = p.call("script.run", source=source,
                    input=dict(binding=build["files"]["binding"]["id"], gameplay=script,
                               hash=b["source"], revision=cfg["revision"], projection=projection),
                    requestKey="mount")["result"]
    assert result["slots"] == b["slots"]
    return b, result["revision"]


def play(p, b, head, folder=None):
    target = b["target"]
    run = start(p, head, folder)
    checkpoints, events = [], []
    reg = {}
    t = 0

    def advance(start_tick, end, after, key):
        step = p.call("run.step", run=run, expectedTick=start_tick, ticks=end - start_tick, requestKey=key)
        assert step["tick"] == end, str(step)[:512]
        cmds = [dict(plugin=NAME, method="inspect", args=dict(target=target)),
                dict(plugin=NAME, method="events", args=dict(target=target, after=after))]
        view = p.call("play.inspect", run=run, extensionQueries=cmds)
        queries = view["extensionQueries"]
        assert end == view["tick"] == queries["tick"]
        assert all(x["tick"] == end for x in queries["rows"])
        assert view["digest"] == step["digest"]
        status, history = (x["value"] for x in queries["rows"])
        assert status["revision"] == b["controller"]["revision"] and status["available"]
        count = history["count"]
        assert not history["missed"] and not history["ahead"]
        assert history["through"] == after + count == status["sequence"], (after, history["through"], count, status)
        batch = [{k: a[i] for k, a in history.items() if isinstance(a, list)} for i in range(count)]
        assert [v["sequence"] for v in batch] == list(range(after + 1, after + 1 + count))
        observed = bodies(p, run)
        owners = verify_owners(b, observed)
        row = dict(tick=end, digest=step["digest"], state=view["state"], status=status,
                   owners=owners, motion={i: observed[i] for i in owners}, batch=batch,
                   readFuel=sum(x["cost"]["fuel"] for x in queries["rows"]))
        return row

    for end in [1, 7, 8, 9, 16, 17, 18, 24, 32, 48]:
        row = advance(t, end, len(events), "step-" + str(end))
        checkpoints.append(row)
        reg[end] = row
        events.extend(row["batch"])
        t = end
        if t == 7:
            mark = p.call("run.snapshot", run=run, expectedTick=t, requestKey="pending")["snapshot"]
            n = len(events)
            refuse = dict(plugin=NAME, method="detach",
                          args=dict(target=target, revision=b["controller"]["revision"], group=2, request=2))
            p.call("play.inspect", run=run, extensionQueries=[refuse], reject="is a command")
            assert p.call("play.inspect", run=run)["digest"] == row["digest"]
    profile = p.call("run.profile", run=run, center=24, radius=24)
    p.call("run.restore", run=run, snapshot=mark, expectedTick=48, requestKey="recover")
    previous = 7
    for end in [8, 9, 16, 17, 18, 24, 32, 48]:
        again = advance(previous, end, n, "restore-" + str(end))
        assert again == reg[end], (end, again["digest"], reg[end]["digest"])
        previous = end
        n += len(again["batch"])
    stop(p, run, 48)
    assert [len(reg[t]["owners"]) for t in (1, 7, 8, 9, 16, 17, 48)] == [3, 3, 2, 2, 2, 3, 3]
    receipts = reg[48]["state"]["receipts"]
    assert receipts["request7"] == receipts["request8"]
    assert all(r["accepted"] and r["affected"] == 1 for r in receipts.values())
    assert [receipts[k]["effective"] for k in ("request7", "request16")] == [8, 17]
    assert len(events) == 12 and len({e["id"] for e in events}) == 12
    if folder:
        gb.write(folder / "profile.json", profile)
        gb.write(folder / "events.json", events)
        gb.write(folder / "binding.json", b)
        route(p, folder, head, checkpoints, dict(ids=list(b["actors"]), captures=[1, 8, 17, 24, 48]))
    return dict(revision=head, receipts=reg[48]["state"]["receipts"],
                hashes=[row["digest"] for row in checkpoints], events=len(events),
                reads=sum(row["readFuel"] for row in checkpoints),
                restored=8, maxQueryFuel=max(row["readFuel"] for row in checkpoints))


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("folder", type=Path)
    ap.add_argument("--no-export", action="store_true")
    ap.add_argument("--play-only", action="store_true")
    ap.add_argument("--full-actors", action="store_true")
    args = ap.parse_args()
    folder = args.folder.resolve()
    folder.mkdir(parents=True)
    with gb.sandbox() as p:
        head = assemble.install(p, [NAME])
        lock = release(p, NAME)
        report = dict(release=lock, projection=not args.full_actors)
        if not args.play_only:
            report["discovery"] = examples(p, NAME, verbose=True)
            report["parity"] = parity(p, lock)
        build, report["source"] = author(p, head, lock)
        binding, head = mount(p, build, report["projection"])
        report["game"] = play(p, binding, head, None if args.no_export else folder)
        gb.write(folder / "installed.json", report)
        print("passed", lock, report["game"]["hashes"][-1], report["game"]["events"], flush=True)


if __name__ == "__main__":
    main()
