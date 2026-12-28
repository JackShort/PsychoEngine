"""Correlate delivered Venom player bytes, route replays, browser actions, recovery and credits."""
import argparse
import hashlib
import json
from pathlib import Path
import sys

sys.dont_write_bytecode = True

from author import Client, record, root
from benchmark import fetch
from collection import read, digest, verify, check_id


def require(ok, message):
    if not ok:
        raise ValueError(message)


def routes(c, receipt):
    """Compare complete versioned recordings including ordered commands and final digest."""
    grouped = {}
    for row in receipt["routes"]:
        name = row["name"]
        saved = grouped.setdefault(name, {})
        mode = row["runner"]
        require(mode not in saved, "Repeated route " + mode + " " + name)
        buf = fetch(c, row["evidence"])
        r = json.loads(buf)
        require(r["verdict"] == "pass" and not r.get("errors") and not r.get("external"), "Failed route " + name)
        require(r["route"] == name and r["runner"] == mode and r["operation"] == "route.play", "Route identity changed")
        require(r["build"] == receipt["build"] and r["revision"] == receipt["revision"], "Route references different build")
        require(r["checks"] == row["checks"] and all(v["pass"] for v in r["checks"]), "Route check mismatch")
        if mode == "browser":
            require(r["seal"] == receipt["verification"]["manifestSha256"], "Browser used different manifest")
        saved[mode] = (r, hashlib.sha256(buf).hexdigest())
    require(grouped, "No replay evidence")
    result = []
    for name, players in grouped.items():
        require(set(players) == {"native", "browser"}, "Missing player for " + name)
        native, sn = players["native"]
        browser, sb = players["browser"]
        for key in ("routeInput", "recording", "receipts"):
            require(native[key] == browser[key], name + " diverges on " + key)
        # The browser appends three independent comparisons to the authored checks.
        extra = browser["checks"][len(native["checks"]):]
        require(browser["checks"][:len(native["checks"])] == native["checks"], name + " differs on authored assertions")
        require(
            {v["assert"] for v in extra} == {"native.status", "native.receipts", "native.recording"}
            and all(v["observed"] == v["expected"] for v in extra),
            name + " failed cross-target comparison",
        )
        require(native["status"].get("outcome") == browser["status"].get("outcome"), name + " outcome mismatch")
        replay = native["recording"]
        require(replay.get("integrity") and replay.get("digest"), "Expected a replay integrity value for " + name)
        result.append(
            dict(
                name=name,
                ticks=replay["ticks"],
                stateDigest=replay["digest"],
                nativeSha256=sn,
                browserSha256=sb,
                browser=browser["browser"],
                platform=browser["platform"],
                input=native["routeInput"],
                checks=native["checks"],
                comparisons=extra,
                outcome=native["status"].get("outcome"),
                recording=replay,
                matches=True,
            )
        )
    return result


def collect(args):
    engine = args.engine.resolve()
    require(engine.is_file(), f"Missing Venom CLI binary at {engine}. Build with scripts/build.sh.")
    proof = verify(engine, args.collection)
    require(proof["kind"] == "webgpu-collection", "Pass the root of a collection")
    apps = {v["id"]: v["player"] for v in proof["games"]}
    web = read(args.browser)
    require(not web.get("errors") and not web.get("sockets"), "Unexpected browser activity")
    tested = {v["id"]: v for v in web["tested"]}
    require(len(tested) == len(web["tested"]) and set(apps) == set(tested), "Incomplete collection tests")
    trace = {p["project"]: p for p in read(args.provenance)["projects"]} if args.provenance else {}
    if args.provenance:
        require(set(trace) == set(apps), "Unexpected provenance scope")
    reports = {}
    for src in args.reports:
        folder = src.resolve()
        receipt = read(folder / "author.json")
        device = folder.with_name(folder.name + "-device")
        log = read(device / "proof.json")
        game = check_id(log["game"])
        actual = apps[game]
        require(game not in reports, "Duplicate receipt for " + game)
        require(actual == receipt["verification"] and receipt["complete"] and not receipt["preview"], "Build changed")
        require(
            tested[game]["build"] == actual["build"]
            and tested[game]["started"] >= 30
            and tested[game]["standalone"],
            "No verified browser launch of " + game,
        )
        require(log["revision"] == receipt["revision"] and log["build"] == actual["build"], "Device played another build")
        require(log["actions"] and not log["errors"] and log["captures"], "Input log missing or failed")
        for label, capture in log["captures"].items():
            check_id(label)
            require(
                capture["sha256"] == digest(device / (label + ".png"))
                and capture["stateSha256"] == digest(device / (label + ".json")),
                "Unmatched capture " + label,
            )
        require(
            digest(args.collection / "covers" / (game + ".png")) in {v["sha256"] for v in log["captures"].values()},
            "Cover missing from player actions",
        )
        if args.provenance:
            item = trace[game]
            require(
                item["manifestSha256"] == actual["manifestSha256"] and item["revision"] == receipt["revision"],
                "Provenance from different build",
            )
        faults = read(folder / "shipping.json")
        require(
            faults["build"] == actual["build"]
            and not any(faults[k] for k in ["external", "errors", "sockets", "uncaught"]),
            "Invalid failure-mode record for " + game,
        )
        events = faults["after"]["events"]
        require(
            faults["devices"] == 2
            and len(events) == 2
            and events[0]["tick"] == events[1]["tick"]
            and faults["fallback"]["mode"] == "memory"
            and faults["import"]["restored"] >= faults["recording"]["tick"],
            "Recovery did not complete on " + game,
        )
        host = Client(engine, folder / "state" if (folder / "state").is_dir() else None)
        host.session = receipt["session"]
        reports[game] = dict(
            build=actual["build"],
            revision=receipt["revision"],
            runtime=receipt["runtime"],
            manifestSha256=actual["manifestSha256"],
            routes=routes(host, receipt),
            device=log,
            launch=tested[game],
            recovery=faults,
        )
    require(set(reports) == set(apps), "Missing project")
    for key in ("cliSha256", "moduleSha256", "bootSha256"):
        require(len({r["runtime"][key] for r in reports.values()}) == 1, "Different player input " + key)

    artifacts = {}
    for label, rel in (
        ("engine", "target/release/engine"),
        ("nativePlayer", "target/native/psychoengine-player"),
        ("wasmPlayer", "target/client/player_bg.wasm"),
        ("webTransfer", "target/client/transfer.wasm"),
    ):
        p = root / rel
        if p.is_file():
            artifacts[label] = {"path": rel, "bytes": p.stat().st_size, "sha256": digest(p)}

    total = sum(len(v["routes"]) for v in reports.values())
    final = dict(
        schema=1,
        toolchain="venom",
        collection=proof["collectionSha256"],
        browser=web["browser"],
        verifiedFiles=proof["verified"],
        matchingRoutes=total,
        provenanceSha256=digest(args.provenance) if args.provenance else None,
        artifacts=artifacts,
        games=reports,
    )
    args.out.parent.mkdir(parents=True, exist_ok=True)
    record(args.out, final)
    print(f"{len(reports)} games, {total} native and browser pairs, {proof['verified']} manifest entries.")
    return final


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine", type=Path, default=root / "target/release/engine")
    p.add_argument("--collection", type=Path, required=True)
    p.add_argument("--browser", type=Path, required=True)
    p.add_argument("--provenance", type=Path)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("reports", type=Path, nargs="+")
    collect(p.parse_args())
