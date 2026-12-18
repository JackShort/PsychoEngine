"""Build both package examples, check fixed-tick cues and replay from native history."""
import argparse
from pathlib import Path
from project import Project, build, key, with_libraries, write


def verify(p, name):
    c = p.client
    examples = p.package / "examples"
    edit = c("script.run", source=with_libraries(examples / f"{name}.psy"),
             input={"gameplay": (examples / f"{name}.game.psy").read_text()},
             requestKey=key())["result"]
    rev = edit["revision"]
    sealed = build(c, p.path, rev, c("plugin.inspect", revision=rev))
    path = "dist/" + sealed["build"]
    c("export.web", path=path, build=sealed["build"], requestKey=key())
    trace = name == "trace-mark"
    assert edit["slots"] == (320 if trace else 151)
    queries = [dict(plugin="vfx", method="stats", args=dict(emitter=e["key"])) for e in edit["emitters"]]
    ticks = [9, 12, 21, 30, 39, 48, 100, 149, 151, 153] if trace else [29, 30, 33, 42, 55, 100, 165]
    run = c("run.start", build=sealed["build"], seat=0, requestKey=key())["run"]
    tick = 0
    samples = []
    try:
        if trace:
            for target, held in [(10, 1), (150, 0), (152, 1)]:
                command = dict(id=f"hover{target}", tick=target, action="input", input={"hover": held})
                c("run.input", run=run, expectedTick=0, command=command, requestKey=key())
        for target in ticks:
            step = c("run.step", run=run, expectedTick=tick, ticks=target-tick, requestKey=key())
            tick = step["tick"]
            assert tick == target, step
            batch = c("play.inspect", run=run, extensionQueries=queries)["extensionQueries"]
            rows = [row["value"] for row in batch["rows"]]
            for row in rows:
                assert row["tick"] == tick and row["dropped"] == row["customErrors"] == 0, row
            live = [row["live"] for row in rows]
            print(name, tick, live, flush=True)
            assert sum(live) <= edit["slots"]
            if trace:
                age = tick-152 if tick >= 152 else tick-10
                assert [n > 0 for n in live] == [age >= i*9 and tick != 151 for i in range(5)]
            elif tick == 30:
                assert live == [1, 36, 0, 0]
            elif tick == 42:
                assert min(live) > 0
            elif tick in (29, 165):
                assert sum(live) == 0
            samples.append(dict(tick=tick, digest=step["digest"], live=live))
        recording = c("run.recording", run=run)["recording"]
        # Rewind to the same fully active frame twice, with future input on the trace.
        active = next(s for s in samples if s["tick"] == (100 if trace else 42))
        for _ in range(2):
            c("run.seek", run=run, expectedTick=tick, tick=active["tick"]-1, requestKey=key())
            step = c("run.step", run=run, expectedTick=active["tick"]-1, ticks=1, requestKey=key())
            tick = step["tick"]
            assert step["digest"] == active["digest"]
            c("run.step", run=run, expectedTick=tick, ticks=3, requestKey=key())
            tick += 3
        write(p.out / "showcase.json", dict(**sealed, export=str(p.path/path), edit=edit,
              samples=samples, seed=recording["seed"], inputs=recording["inputs"]))
    finally:
        c("run.stop", run=run, expectedTick=tick, requestKey=key())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--engine", type=Path)
    args = parser.parse_args()
    for name in ("industrial-blast", "trace-mark"):
        verify(Project(args.package, args.out / name, engine=args.engine), name)
