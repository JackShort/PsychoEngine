"""Cross-check a G10 sample through public agent operations on a private copy."""
import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

from visual_diagnostics import Client, binary, root


def copy_project(source, target):
    target.mkdir(parents=True)
    for name in ["game.json", "game.lock", "assets", "scripts", "scenes", "ui", "routes", "kits"]:
        src = source / name
        if src.is_dir():
            shutil.copytree(src, target / name)
        elif src.is_file():
            shutil.copyfile(src, target / name)


def rows(c, evidence, table):
    cursor = None
    records = []
    while True:
        page = c("view.records", evidence=evidence, table=table, limit=100,
                 **({"cursor": cursor} if cursor else {}))
        records.extend(page["rows"])
        cursor = page.get("cursor")
        if not cursor:
            assert page["total"] == len(records)
            return records


def validate(c, out, source, sweep, both):
    stage = out / "game"
    copy_project(source, stage)
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    job = c("build.create", revision=opened["revision"], requestKey="compile")["id"]
    completed = c("job.wait", job=job, timeoutMs=120000)
    assert completed["state"] == "succeeded", completed
    build = completed["result"]["build"]
    app = stage / ".engine" / "builds" / build / ("app-" + build)
    if not sweep:
        sweep = out / "standard"
        for profile in (["standard", "compact"] if both else ["standard"]):
            subprocess.run(["node", "tests/plugins/motion-sweep.mjs", "--root=" + str(app), "--content=.", "--client=.",
                            "--out=" + str(out / profile), "--jitter=1", "--compact=" + str(int(profile == "compact"))],
                           cwd=root, check=True, timeout=240)
    sample = json.loads((sweep / "result.json").read_text())
    for key, name in [("client", "player_bg.wasm"), ("scene", "world.json"),
                      ("code", "orders.psbc"), ("manifest", "scenery.json")]:
        assert hashlib.sha256((app / name).read_bytes()).hexdigest() == sample["source"][key], (
            "The prior sweep has different " + name + ". Omit --sweep to use the sealed build.")
    subject = json.loads((sweep / "inspection.json").read_text())
    initial = json.loads((sweep / "opening.json").read_text())["ledger"]["roster"]
    run = c("run.start", build=build, requestKey="start")["run"]
    rider = subject["person"]["tag"]
    mount = subject["mount"]["tag"]
    tick = next(x for x in sample["temporal"] if x["name"] == "saddle")["tick"]
    pinned = c("run.step", run=run, expectedTick=0, ticks=tick, requestKey="pose")
    query = dict(build=build, run=run, tick=tick, entity=str(rider), requestKey="close",
                 profile="compact" if sample["method"]["compact"] else "standard",
                 camera=dict(**subject["cam"], wind=1.55, fog=1.35),
                 width=512, height=320, passes=["color", "ids", "velocity", "cost"],
                 overlays=["skeleton", "bounds", "joints"])
    result = c("view.diagnose", **query)
    assert result["verdict"] == "pass" and all(result["unchanged"].values()), result
    assert result["frameStamp"]["digest"] == pinned["digest"]
    evidence = result["evidence"]
    report = {key: rows(c, evidence, key) for key in ("roster", "batches", "regions", "contacts")}
    identity = lambda v: tuple(v.get(k) for k in ("tag", "kind", "entity", "role", "owner", "formation", "mount", "rider"))
    assert len(report["roster"]) == len(initial) == 272
    summary = result["rosterSummary"]
    assert summary["expected"] == 272 and not summary["missing"] and not summary["duplicates"]
    assert list(map(identity, report["roster"])) == list(map(identity, initial))
    pair = c("view.records", evidence=evidence, table="roster", tag=rider)["rows"][0]
    assert pair["mount"] == mount and pair["seat"]["drift"] < .001
    assert pair["seat"]["reinGrip"] < .001 and pair["seat"]["reinJoin"] < .001
    assert len(pair["supportNormal"]) == 3 and -3.142 <= pair["heading"] <= 3.142
    flags = [v["cloth"] for v in report["roster"] if v["kind"] == "banner" and v["allocated"]]
    assert flags and all(len(v["center"]) == len(v["normal"]) == len(v["tint"]) == 3 for v in flags)
    hooves = c("view.records", evidence=evidence, table="contacts", tag=mount)["rows"][0]
    assert len(hooves["points"]) == 4 and all(x["support"] == "@terrain" for x in hooves["points"])
    assert len(report["contacts"]) == 200
    assert sum(b["instances"] for b in report["batches"]) == sum(row["allocated"] for row in report["roster"])
    assert all(r["available"] and (r["permanent"] or r["ready"]) for r in report["regions"])
    assert result["jointCount"] and result["visibleFraction"] > 0
    assert c("run.inspect", run=run)["digest"] == pinned["digest"]
    report.update(visibility=result["visibility"], pair=pair, hooves=hooves, unchanged=result["unchanged"],
                  stamp=result["frameStamp"], summary=summary)
    (out / "public.json").write_text(json.dumps(report, indent=2))
    items = [("presented", "Mounted formation"), ("context-skeleton", "Current pivots"),
             ("isolated-color", "Rider"), ("context-ids", "Scene IDs"),
             ("context-velocity", "Screen motion"), ("context-cost", "Raster fragments")]
    sheet = c("view.sheet", tiles=[dict(artifact=result["captures"][k], label=t) for k, t in items],
              columns=3, tileWidth=420, requestKey="compare")
    (out / "pair.png").write_bytes(binary(c, sheet["image"]))
    print("Agent roster and rendered pair verified", build, tick, rider, mount, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--project", type=Path, default=root / "examples/four-banners")
    parser.add_argument("--sweep", type=Path, help="Reuse observations from an identical build")
    parser.add_argument("--both", action="store_true", help="Run Standard and Compact on the same sealed build")
    parser.add_argument("--out", type=Path)
    a = parser.parse_args()
    out = a.out.resolve() if a.out else Path(tempfile.mkdtemp(dir=root / "target", prefix="motion-ledger-"))
    out.mkdir(parents=True, exist_ok=True)
    c = Client(a.engine.resolve(), out / "state")
    c.env.pop("ENGINE_SOCKET", None)
    validate(c, out, a.project.resolve(), a.sweep.resolve() if a.sweep else None, a.both)


if __name__ == "__main__":
    main()
