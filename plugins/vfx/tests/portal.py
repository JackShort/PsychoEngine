"""Install, control, verify and export the live portal through public tools."""
from project import PLUGIN, Project, key, write, with_libraries, build
import argparse
import json
from pathlib import Path


def scene(p, direct=False):
    package = p.cook("describe", {})["report"]
    source = json.loads((PLUGIN / "presets/portal.json").read_text())
    by_name = not direct and "portal" in package["presets"]
    args = {"preset": "portal"} if by_name else {"effect": source}
    plan = p.cook("validate", args, save="plan")
    assert not plan["report"]["warnings"]
    assert plan["report"]["slots"] <= 2048
    params = dict(release=p.release, gameplay=(PLUGIN / "examples/portal.game.psy").read_text())
    if not by_name:
        params["effect"] = source
    result = p.client("script.run", source=with_libraries(PLUGIN / "examples/portal.psy"),
                      input=params, requestKey=key())["result"]
    assert result["effect"] == plan["report"]["digest"]
    p.rev = result["revision"]
    print("Activated", p.rev, "named preset" if by_name else "direct document", flush=True)
    return write(p.out / "scene.json", result)


def export(p, active):
    c = p.client
    doc = c("plugin.documents", document="portal", revision=p.rev)["rows"][0]
    assert doc["digest"] == active["effect"] and doc["active"]
    write(p.out / "source.json", doc)
    inspection = write(p.out / "installed.json", c("plugin.inspect", revision=p.rev))
    sealed = build(c, p.path, p.rev, inspection)
    bid = sealed["build"]
    path = "dist/" + bid
    web = c("export.web", path=path, build=bid, requestKey="seal-" + bid)
    assert web["build"] == bid and (p.path / path / "index.html").is_file()
    sealed.update(export=str(p.path / path), project=str(p.path), release=p.release, source=active)
    print("Exported", bid, flush=True)
    return write(p.out / "author.json", sealed)


def play(p, auth):
    c = p.client
    run = c("run.start", build=auth["build"], seat=0, requestKey=key())["run"]
    tick = 0
    baseline = []
    for target in (1, 2, 12, 48, 97, 121, 145, 181):
        result = c("run.step", run=run, expectedTick=tick, ticks=target-tick, requestKey=key())
        state = c("play.inspect", run=run)
        if result["tick"] != target:
            write(p.out/"failure.json", dict(step=result, live=state))
            raise RuntimeError(str(result)[:900])
        ext = state["extensions"]["vfx"]
        baseline.append(dict(tick=target, digest=result["digest"], state=state["state"],
                             extension=ext))
        tick = result["tick"]
    recording = c("run.recording", run=run)["recording"]
    write(p.out/"recording.json", recording)
    c("run.stop", run=run, expectedTick=tick, requestKey=key())
    write(p.out/"commits.json", baseline)
    summary = baseline[-1]["state"]["observed"]
    assert summary["errors"] == summary["losses"] == 0
    assert min(summary[k] for k in ("knots", "prisms", "sparks")) > 0
    print("Observed", summary, flush=True)
    result = c("route.play", route="gallery", build=auth["build"],
               runner="native", requestKey=key())
    write(p.out / "route.json", result)
    assert result["verdict"] == "pass", str(result)[:900]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--direct", action="store_true")
    parser.add_argument("--engine", type=Path, help="Pinned engine binary")
    args = parser.parse_args()
    p = Project(args.package, args.out, engine=args.engine)
    edit = scene(p, args.direct)
    seal = export(p, edit)
    play(p, seal)
