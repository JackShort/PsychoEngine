"""Check that cursors survive changing transports and JSON property order."""
from itertools import permutations
import json
from engine_fixture import fixture


def exercise(p):
    call = p.call
    ops = [dict(op="game.set", field="play.sdk", value={"version": 1}),
           dict(op="script.set", id="game", source="return {step(f){return {}}}")]
    for i, actor in enumerate(["lantern", "guide", "bird", "skiff"]):
        ops.append(dict(op="create", id=actor, at=[i, 0, 0], components={"Driver": {}}))
    rev = call("scene.patch", base=call("session.attach")["revision"],
               ops=ops, requestKey="cast")["revision"]
    runs = {}
    try:
        for key in ("a", "b"):
            run = call("run.start", revision=rev, requestKey=key)["run"]
            runs[run] = 0
            runs[run] = call("run.step", run=run, expectedTick=0, ticks=6, requestKey=key+"6")["tick"]
        a, b = runs
        assert runs[a] == runs[b] == 6
        op = "play.actors"
        query = dict(run=a, fields=["translation", "clip", "seconds"], limit=2)
        first = call(op, **query)
        assert first["tick"] == 6 and first["total"] == 4 and first["truncated"]
        inputs = {**query, "cursor": first["cursor"]}
        second = call(op, **inputs)
        assert second["tick"] == 6 and not second["truncated"]
        assert sorted(row["id"] for row in first["rows"]+second["rows"]) == ["bird", "guide", "lantern", "skiff"]
        n = 0
        for keys in permutations(inputs):
            args = {k: inputs[k] for k in keys}
            assert call(op, **args) == second
            n += 1
        reverse = dict(reversed(list(inputs.items())))
        assert p.mcp(op, **reverse) == second
        ps = call("script.run", input=reverse, requestKey="ps",
                  source='return await call("play.actors",ctx.input)')["result"]
        assert ps == second
        for change in [dict(run=b), dict(fields=list(reversed(inputs["fields"]))),
                       dict(limit=3), dict(dormant=True), dict(id="guide")]:
            call(op, **{**inputs, **change}, reject="cursor_expired")
        assert call(op, **query) == first and call(op, **reverse) == second
        runs[a] = call("run.step", run=a, expectedTick=6, ticks=1, requestKey="a7")["tick"]
        call(op, **reverse, reject="cursor_expired")
        return dict(orders=n, tick=first["tick"], cli=True, mcp=True, psychoscript=True,
                    staleRejected=["run", "field order", "limit", "dormancy", "id", "tick"])
    finally:
        for i, (run, tick) in enumerate(runs.items()):
            call("run.stop", run=run, expectedTick=tick, requestKey=f"stop{i}")


if __name__ == "__main__":
    with fixture("cursor-order") as (project, _):
        print(json.dumps(exercise(project), indent=2))
