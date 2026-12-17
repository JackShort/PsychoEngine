"""Add verified browser replays to a completed native author.py export without rebuilding it."""
import argparse
from pathlib import Path

from author import Client, record
from collection import read, verify
from release import require, routes


def replay(engine, folder):
    path = folder / "author.json"
    report = read(path)
    require(report.get("complete") is True and report.get("preview") is False,
            "Pass a completed export from author.py")
    project = Path(report["project"]).resolve(strict=True)
    export = Path(report["export"]).resolve(strict=True)
    require(verify(engine, export) == report["verification"], "Export differs from the verified build")
    state = folder / "state"
    client = Client(engine, state if state.is_dir() else None)
    client.session = report["session"]
    active = client("session.attach")
    require(Path(active["project"]).resolve() == project and active["revision"] == report["revision"],
            "The authoring session has moved. Use the original revision")
    build = report["build"]
    require(client("build.verify", build=build) == report["verification"], "Build seal changed")
    names = [r["id"] for r in client("route.list")["routes"]]
    existing = {(r["runner"], r["name"]): r for r in report["routes"]}
    require(names and len(existing) == len(report["routes"]) and
            all(("native", name) in existing for name in names) and
            all(mode in ("native", "browser") and name in names and r["verdict"] == "pass"
                for (mode, name), r in existing.items()), "Missing, failed, repeated or unknown native or browser run")
    # Keep the existing native receipt intact on any browser failure. Successful
    # requests are idempotent, even if a later route interrupts this batch.
    staged = dict(report, routes=list(report["routes"]))
    for name in names:
        if ("browser", name) in existing:
            continue
        result = client("route.play", route=name, build=build, runner="browser",
                        requestKey=f"replay/{build}/{name}")
        require(result["verdict"] == "pass", f"{name} failed browser replay {str(result)[:1000]}")
        staged["routes"].append(dict(name=name, runner="browser", verdict="pass",
                                    checks=result["checks"], evidence=result["evidence"]))
        print(name, "browser passed", flush=True)
    paired = routes(client, staged)
    require(read(path) == report and client("session.attach")["revision"] == report["revision"],
            "An author changed this export during replay")
    if staged != report:
        record(path, staged)
    print(build, len(paired), "pairs verified", sum(r["ticks"] for r in paired), "ticks")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, required=True, help="Original pe launcher")
    parser.add_argument("reports", nargs="+", type=Path, help="Directories containing author.json")
    args = parser.parse_args()
    for folder in args.reports:
        replay(args.engine.resolve(strict=True), folder.resolve(strict=True))
