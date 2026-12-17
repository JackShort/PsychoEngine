"""Check real-time indirect light against the sealed battle and save its raw observations."""
import argparse
import hashlib
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client, record
from benchmark import fetch
from collection import read, verify

SIGNALS = {"battle.roster", "source.outsideDirectRange", "reference.signal", "seal.leak",
           "indirect.hue", "second.bounce", "direct.fixed", "change.on", "change.off",
           "frozen.control", "seal.live", "light.independentOfGame", "rider.colorTransfer"}


def check(app, report, raw, profile):
    for key in ("build", "revision"):
        if raw.get(key) != app[key] or report.get(key) != app[key]:
            raise ValueError("Mismatched " + key)
    if raw["operation"] != "gi.measure" or raw["seal"] != app["verification"]["manifestSha256"]:
        raise ValueError("Lighting evidence from a different experiment or seal")
    if raw["profile"] != profile or report["profile"] != profile:
        raise ValueError("Wrong graphics profile")
    checks = raw["checks"]
    if report["checks"] != checks or report["summary"] != raw["summary"]:
        raise ValueError("Report differs from retained artifact")
    if not SIGNALS.issubset(c["assert"] for c in checks):
        raise ValueError("Missing required lighting control")
    failed = [c["assert"] for c in checks if c["pass"] is not True]
    if report["verdict"] != "pass" or raw["verdict"] != "pass" or failed:
        raise ValueError(f"Lighting response failed {failed}")


def run(cli, folder, destination, profile):
    app = read(folder/"author.json")
    host = Client(cli, folder/"state" if (folder/"state").is_dir() else None)
    host.session = app["session"]
    if verify(cli, Path(app["export"])) != app["verification"]:
        raise ValueError("Export no longer matches the sealed player")
    out = destination / profile
    out.mkdir(exist_ok=True, parents=True)
    build = app["build"]
    result = host("gi.measure", build=build, profile=profile, requestKey=f"response-{profile}-{build}")
    payload = fetch(host, result["evidence"])
    (out/"raw.json").write_bytes(payload)
    record(out/"report.json", result)
    check(app, result, json.loads(payload), profile)
    print(profile, build, hashlib.sha256(payload).hexdigest(), len(result["checks"]), "checks passed")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("receipt", type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--engine", required=True, type=Path)
    p.add_argument("--profile", required=True, choices=("standard", "compact"))
    args = p.parse_args()
    run(args.engine.resolve(), args.receipt.resolve(), args.out.resolve(), args.profile)
