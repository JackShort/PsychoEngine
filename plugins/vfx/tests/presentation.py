"""Seal both controls then compare GPU rows with the typed CPU interpreter.

Run 'python3 -B tests/presentation.py prepare PACKAGE OUT', then
'node tests/presentation.mjs OUT', then 'python3 -B tests/presentation.py verify PACKAGE OUT'.
Use the same pinned SDK and package for all three phases. The optional
pressure phase compares guest fuel and channel data against --baseline PACKAGE.
For the derived grid fixture use a fresh OUT and add --grid to prepare.
"""
import argparse
import hashlib
import json
from pathlib import Path
from project import Project, artifact_bytes, build, key, with_libraries, write


def read(file):
    return json.loads(file.read_bytes())


def pressure(args):
    """Run independently of WebGPU, after prepare. Compare the same births."""
    scene = read(args.out/"scene.json")
    example = scene["effect"]
    grid = scene.get("grid",False)
    active = "grid" if grid else "display"
    measurements = []
    for instances, count in [(1, 2048), (16, 64)]:
        group = []
        for label, package in [("baseline",args.baseline), ("plain",args.package), (active,args.package)]:
            project = Project(package, args.out/f"burst-{instances}-{label}", args.engine)
            emitter = dict(id="wave", capacity=2048, spawn=dict(bursts=[dict(time=0, count=count)]),
                           init=dict(life=1), render=[dict(type="sprite")])
            if label == active:
                emitter["presentation"] = example["emitters"][0 if grid else 1]["presentation"]
            effect = dict(schema=1, id="plain", params=example["params"], emitters=[emitter])
            plan = project.cook("create", dict(effect=effect))
            config = artifact_bytes(project.client, plan["files"]["config"]["id"])
            setup = project.out/"setup.json"
            if not setup.exists():
                write(setup, project.bind(plan))
            assert read(setup)["revision"] == project.rev
            calls = [dict(tick=1, method="play", args=dict(request=i+1, seed=7+i)) for i in range(instances)]
            guest = project.client("plugin.run", id="vfx", case=dict(ticks=3, calls=calls))["report"]
            write(project.out/"guest.json", guest)
            assert all(m["result"]["status"] == 1 for m in guest["methods"])
            used = {k:v["used"] for k,v in guest["channels"].items()}
            assert used["particles"] == instances * count * 64
            assert used.get("display", 0) == (instances * 272 if label == active else 0)
            group.append(dict(case=label, release=project.release, instances=instances,
                fuel=[h["postPhysics"]["fuel"] for h in guest["hooks"]], used=used,
                particles=guest["channels"]["particles"]["digest"],
                config=hashlib.sha256(config).hexdigest(), graph=plan["report"]["budget"]["graph"]["reservations"]))
        assert len(set(row["particles"] for row in group)) == 1
        assert group[0]["config"] == group[1]["config"]
        print(instances, "instances, baseline/plain/"+active+" postPhysics fuel", [row["fuel"] for row in group])
        measurements.extend(group)
    write(args.out/"pressure.json", measurements)


def prepare(p, enabled, grid=False):
    c = p.client
    stage = p.out/"scene.json"
    if not stage.exists():
        text = with_libraries(p.package/"examples/display.psy")
        rule = (p.package/"examples/display.game.psy").read_text()
        options = dict(enabled=enabled, gameplay=rule)
        if grid:
            source = p.cook("describe",dict(topic="grid"))["report"]["details"]["source"]
            assert source == (p.package/"examples/grid.psy").read_text()
            example = c("script.run",source=source,input={},requestKey=key())["result"]
            write(p.out/"example.json",example)
            options["effect"] = example["effect"]
        scene = c("script.run", source=text, input=options,
                  requestKey=key())["result"]
        scene["grid"] = grid
        write(stage, scene)
        p.rev = scene["revision"]
    scene = read(stage)
    assert scene.get("grid",False) == grid
    assert p.rev == scene["revision"] and bool(scene["graphics"]) == enabled
    plan = p.cook("inspect", dict(effect=scene["effect"], particles=1, handle=257,
                                  parameters=["height"]), save="inspect")["report"]
    assert plan["graphics"] == scene["graphics"] and plan["digest"] == scene["digest"]
    assert plan["parameters"][0]["changes"]["affects"] == ("live" if enabled else "unused")
    if enabled and grid:
        assert plan["graphics"]["looks"]["bytes"] == 13632
        op = plan["emitters"][0]["presentation"]["grid"]
        assert op["dimensions"] == [8,8] and op["filter"]["iterations"] == 2
        assert 0 < op["instructions"] == len(op["sourceMap"]) <= 24
    elif enabled:
        assert plan["graphics"]["looks"]["bytes"] == 2400
        assert [r["presentation"]["id"] for r in plan["emitters"][1:]] == ["wobble", "flare"]
        for item in plan["emitters"][1:]:
            op = item["presentation"]
            assert 0 < op["instructions"] == len(op["sourceMap"]) <= op["limit"] == 24
    if not (p.out/"author.json").exists():
        sealed = build(c, p.path, p.rev, c("plugin.inspect", revision=p.rev))
        path = "dist/" + sealed["build"]
        c("export.web", build=sealed["build"], path=path, requestKey=key())
        write(p.out/"author.json", dict(**sealed, export=str(p.path/path), release=p.release))
    auth = read(p.out/"author.json")
    assert auth["release"] == p.release and auth["revision"] == p.rev
    calls = [dict(tick=1, method="play", args=dict(request=1, seed=7)),
             dict(tick=1, method="play", args=dict(request=2, seed=9))]
    start = c("plugin.run", id="vfx", case=dict(ticks=1, calls=calls))["report"]
    handle = start["methods"][1]["result"]["handle"]
    calls.append(dict(tick=2, method="comfort", args=dict(handle=handle, reducedFlash=True)))
    guest = c("plugin.run", id="vfx", case=dict(ticks=3, calls=calls))["report"]
    assert guest["channels"]["display"]["used"] == (544 if enabled else 0)
    assert all(m["result"]["status"] == 1 for m in guest["methods"])
    write(p.out/"guest.json", guest)
    run = c("run.start", build=auth["build"], seat=0, requestKey=key())["run"]
    query = plan["query"]["extensionQueries"]
    t, samples = 0, []
    try:
        for tick in [6, 12, 14, 16, 24, 31]:
            row = c("run.step", run=run, expectedTick=t, ticks=tick-t, requestKey=key())
            t = row["tick"]
            assert t == tick
            batch = c("play.inspect", run=run, extensionQueries=query)["extensionQueries"]
            if tick < 30:
                assert abs(batch["rows"][1]["value"]["value"][0] - (.08 if tick < 10 else .34)) < 1e-6
            samples.append(dict(tick=t, digest=row["digest"], rows=batch["rows"]))
        seed = c("run.recording", run=run)["recording"]["seed"]
        write(p.out/"native.json", dict(seed=seed, query=query, samples=samples))
    finally:
        c("run.stop", run=run, expectedTick=t, requestKey=key())
    print("Sealed", auth["build"], "programs", enabled, flush=True)


def check_products(p):
    """The live document must survive missing or substituted display data."""
    plan = read(p.out/"inspect.json")
    source = read(p.out/"scene.json")
    other = source["effect"]
    if source.get("grid"):
        other["emitters"][0]["presentation"]["grid"]["iterations"] = 3
    else:
        other["emitters"][1]["presentation"]["inputs"]["height"] = .43
    alternate = p.cook("validate", dict(effect=other))
    assert alternate["files"]["presentation"]["id"] != plan["files"]["presentation"]["id"]
    args = dict(id="vfx", base=p.rev, document=other["id"], expected=source["digest"],
                source=plan["files"]["source"]["id"], config=plan["files"]["config"]["id"],
                invocation=plan["invocation"]["id"], dryRun=True)
    errors = []
    for buffers, why in [({}, "supply buffers.looks"),
                         ({"looks":plan["files"]["config"]["id"]}, "product presentation"),
                         ({"looks":alternate["files"]["presentation"]["id"]}, "product presentation")]:
        try:
            p.client("plugin.apply", **args, buffers=buffers, requestKey=key())
        except RuntimeError as error:
            assert why in str(error), error
            errors.append(str(error))
        else:
            raise AssertionError("missing or substituted display data accepted")
    assert p.bind(plan, expected=source["digest"], dry=True)["base"] == p.rev
    assert p.client("session.attach")["revision"] == p.rev
    write(p.out/"refusals.json", errors)


def verify(p, profile):
    effect = read(p.out/"scene.json")["effect"]
    auth = read(p.out/"author.json")
    proof = read(p.out/f"{profile}-frames.json")
    assert proof["release"] == p.release and proof["build"] == auth["build"]
    comparisons = []
    grid = read(p.out/"scene.json").get("grid",False)
    for frame in proof["frames"]:
        if frame["label"] not in ["early", "raised", "paused", "jump"]:
            continue
        # Compare actual committed channel values, including age, tint and
        # evaluated instance parameters. Never feed back a displayed row.
        for sample in frame["samples"]:
            name = effect["emitters"][sample["emitter"]]["id"]
            extra = {"instanceTick":sample["instanceTick"]} if grid else {}
            report = p.cook("previewDisplay", dict(effect=effect, emitter=name,
                             particle=sample["particle"], params=sample["params"], **extra))["report"]
            cpu = report["displaySample"]
            assert not cpu["gpuMeasured"] and cpu["applied"] == (sample["instance"] == 0)
            def lanes(x):
                return x if isinstance(x, list) else [x]
            assert all(len(lanes(actual)) == len(lanes(cpu[field]))
                       for field, actual in sample["display"].items())
            error = max(abs(a-b) for field, actual in sample["display"].items()
                        for a, b in zip(lanes(actual), lanes(cpu[field])))
            assert error < 2e-5, (frame["label"], cpu, sample, error)
            if grid:
                assert cpu["grid"]["applied"] == cpu["applied"]
                if cpu["applied"]:
                    cells = cpu["grid"]["cells"]
                    assert len(cells) == len(frame["field"]["cells"]) == 64
                    e = max(abs(a-b) for row,gpu in zip(cells,frame["field"]["cells"]) for a,b in zip(row,gpu))
                    assert e < 2e-5, (frame["label"], e)
                    extra.update(cells=64, cellMaxAbs=e)
            comparisons.append(dict(label=frame["label"], emitter=name, instance=sample["instance"],
                                    id=cpu["id"], maxAbs=error, **extra))
    assert len(comparisons) == (8 if grid else 16)
    result = dict(profile=profile, release=p.release, build=auth["build"], comparisons=comparisons,
                  maxAbs=max(c["maxAbs"] for c in comparisons))
    write(p.out/f"{profile}-reference.json", result)
    print(profile, len(comparisons), "reference rows, max absolute error", result["maxAbs"])
    comparison = read(p.out/f"{profile}-comparison.json")
    control = read(p.out/"off"/f"{profile}-frames.json")
    assert comparison["builds"] == [proof["build"], control["build"]]
    assert comparison["release"] == control["release"] == p.release
    assert proof["player"] == control["player"] == auth["playerSha256"]
    def timestamps(data, stage_name="publish"):
        # A delayed result appears in several reports. Count each frame once.
        distinct = {}
        for frame in data["frames"]:
            stage = next(s for s in frame["passes"] if s["name"].endswith("."+stage_name))
            timing = stage.get("timing") or {}
            gpu = timing.get("gpu")
            if gpu is None:
                continue
            assert timing["unit"] == "ms" and 0 < timing["frame"] <= frame["frame"]
            assert distinct.setdefault(timing["frame"], gpu) == gpu
        return [dict(frame=k, ms=v) for k,v in sorted(distinct.items())]
    details = {}
    if grid:
        details = dict(cpuReferenceCells=sum(c.get("cells",0) for c in comparisons),
                       cellMaxAbs=max(c.get("cellMaxAbs",0) for c in comparisons),
                       generateTimestamps=dict(on=timestamps(proof,"generate"),off=timestamps(control,"generate")))
    return dict(profile=profile, browser=proof["browser"], device=proof["device"], **details,
                size=[proof["width"], proof["height"]], comparison=comparison,
                cpuReferenceRows=len(comparisons), cpuReferenceMaxAbs=result["maxAbs"],
                displayedRows=sum(frame["changed"] for frame in proof["frames"]),
                bypassRows=sum(frame["bypassed"] for frame in proof["frames"]),
                publishTimestamps=dict(on=timestamps(proof), off=timestamps(control)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=["prepare", "verify", "pressure"])
    parser.add_argument("package", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("engine", type=Path, nargs="?")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--grid", action="store_true")
    args = parser.parse_args()
    if args.phase == "pressure":
        if not args.baseline:
            parser.error("pressure requires --baseline PACKAGE")
        pressure(args)
        raise SystemExit
    primary = Project(args.package, args.out, args.engine)
    if args.phase == "prepare":
        prepare(primary, True, args.grid)
        check_products(primary)
        prepare(Project(args.package, args.out/"off", args.engine), False, args.grid)
        fx = read(args.out/"scene.json")["effect"]
        for emitter in fx["emitters"]:
            emitter.pop("presentation", None)
        assert fx == read(args.out/"off/scene.json")["effect"]
        a, b = [read(folder/"native.json") for folder in [args.out, args.out/"off"]]
        assert a["seed"] == b["seed"] and a["query"] == b["query"]
        assert [row["rows"] for row in a["samples"]] == [row["rows"] for row in b["samples"]]
        a, b = [read(folder/"guest.json") for folder in [args.out, args.out/"off"]]
        for k in ("particles","extras","lamps","veils"):
            assert a["channels"][k] == b["channels"][k]
        print("postPhysics fuel by tick, on/off",
              [[h["postPhysics"]["fuel"] for h in report["hooks"]] for report in (a,b)])
    else:
        profiles = [verify(primary, mode) for mode in ("standard", "compact")]
        write(primary.out/"summary.json", dict(release=primary.release, profiles=profiles, **primary.sdk))
