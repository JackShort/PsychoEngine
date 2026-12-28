"""A carried camera and actor pass between named cells at large coordinates.

The mission receives its reward from an unloaded entity on an exact tick.
Compare the original recording and a seek, and optionally compare every
native ledger with the player exported under WebAssembly.
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture

FILES = Path(__file__).resolve().parents[1] / "fixtures"


def author(p, streaming, typed=False):
    script = "levels_cells.typed.venom" if typed else "levels_cells.game.venom"
    result = p.call("script.run", source=(FILES / "levels_cells.venom").read_text(),
                    input={"gameplay": (FILES / script).read_text(),
                           "streaming": streaming}, requestKey="cells")["result"]
    assert result["table"] and bool(result["segment"]) == streaming, result
    return result["revision"]


def exercise(p, streaming, typed=False):
    rev = author(p, streaming, typed)
    call = p.call
    run = call("run.start", revision=rev, seat=0, requestKey="start")["run"]
    tick = 0
    evidence = {}
    def advance(to, label):
        nonlocal tick
        status = call("run.step", run=run, expectedTick=tick, ticks=to-tick, requestKey=f"{label}-{to}")
        assert status["tick"] == to and not status.get("error"), status
        tick = to
        play = call("play.inspect", run=run)
        level = play["level"]
        assert level["cell"]["tick"] == tick, level
        assert play["digest"] == status["digest"], status
        return {"level": level, "state": play["state"], "ui": play["ui"], "digest": play["digest"]}

    for t in (16, 57, 58, 60, 64, 94, 105, 144, 156, 160, 200):
        evidence[t] = advance(t, "go")
    assert evidence[16]["level"]["cell"]["warm"] == "ridge"
    assert evidence[57]["level"]["refs"]["cart"]["status"] == "unloaded"
    assert evidence[57]["level"]["distant"]["delivery"]["completedAt"] == 57
    assert evidence[58]["state"]["reward"] == 19 and evidence[58]["state"]["triggered"] == 57
    assert evidence[60]["level"]["pending"]["at"] == 64 and evidence[60]["level"]["cell"]["warm"] is None
    entry = evidence[64]
    assert entry["level"]["id"] == "ridge" and entry["level"]["entered"] == 64
    assert entry["state"]["atEntry"] == 9 and entry["state"]["priorTick"] == 63, entry
    assert entry["state"]["transferred"] == -16.0625 and entry["state"]["offscreen"] == "unloaded"
    assert evidence[94]["level"]["distant"]["tide"]["paused"]
    assert not evidence[105]["level"]["distant"]["tide"]["paused"]
    assert evidence[144]["level"]["distant"]["tide"]["completedAt"] == 144
    assert evidence[156]["level"]["pending"]["at"] == 160
    final = evidence[200]
    assert final["level"]["refs"]["cart"]["status"] == "loaded"
    assert final["level"]["id"] == "kiln" and final["ui"]["room"] == "kiln"
    assert final["level"]["refs"]["hero"]["handle"]["generation"] == 1
    assert final["level"]["cell"]["focus"]["local"][0] == 0.375
    assert call("run.recording", run=run)["recording"]["digest"] == final["digest"]
    call("run.seek", run=run, expectedTick=tick, tick=58, requestKey="rewind")
    tick = 58
    for t in (64, 105, 160, 200):
        assert advance(t, "replay") == evidence[t], t
    report = {"typed": typed, "streaming": streaming, "revision": rev, "tick": tick, "digest": final["digest"]}
    if p.client:
        p.export(rev)
        report["ledger"] = p.compare(run)
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    for compiled in (False, True):
        for terrain in (False, True):
            with fixture("level-cells") as (p, _):
                exercise(p, terrain, compiled)
