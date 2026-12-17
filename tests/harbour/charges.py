"""Check actual package budgets against declarations and public cooker forecasts."""
import argparse
import hashlib
import json
from pathlib import Path
from compose import ALL, BUDGETS, ROOT, assemble, gb


def verify(ok, what):
    if not ok:
        raise ValueError(what)


def charges(row, lock, root=ROOT):
    name = row["id"]
    package = root / "plugins" / name
    spec = json.loads((package / "plugin.json").read_bytes())
    entry = spec["wasm"]
    payload = (package / entry["entry"]).read_bytes()
    expected = entry["manifest"]
    actual = row["manifest"]
    guest = actual["simulation"]
    declared = expected["simulation"]
    channels = guest.get("channels", {})
    verify(spec["id"] == name and spec["version"] == lock["version"], name + " version")
    verify(len(payload) == row["bytes"], name + " binary length")
    verify(set(lock["permissions"]) == set(spec["permissions"]) == set(row["grants"]), name + " permissions")
    verify(spec["resources"] == expected["limits"] == actual["limits"], name + " guest limits")
    verify(declared.get("stateBytes", 0) == guest.get("stateBytes", 0), name + " state capacity")
    widths = lambda d: {key: v["maxBytes"] for key, v in d.items()}
    verify(widths(declared.get("channels", {})) == widths(channels), name + " channel capacities")
    item = dict(version=spec["version"], release=lock["sha256"],
                payload=hashlib.sha256(payload).hexdigest(), moduleBytes=len(payload),
                memoryBytes=65536 * actual["limits"]["memoryPages"],
                stateBytes=guest.get("stateBytes", 0), channelBytes=sum(widths(channels).values()),
                channels=widths(channels), gpu=dict(bytes=0, invocations=0, vertices=0), passes=[])
    light = guest.get("lights")
    if light:
        capacity = light["capacity"]
        verify("lights.write" in row["grants"] and light == declared.get("lights") and
               0 < capacity <= 16 and item["channels"][light["channel"]] == capacity * 64,
               name + " illumination capacity")
        item["lightRows"] = capacity
    graph = expected.get("gpu")
    loaded = row.get("gpu")
    verify(bool(graph) == bool(loaded), name + " GPU presence")
    if not graph:
        return item
    recounted = gb.graph(graph)["budget"]
    estimate = loaded["estimate"]
    for key, value in recounted.items():
        verify(graph["budget"][key] == actual["gpu"]["budget"][key] == estimate[key] == value,
               name + " GPU " + key)
    expected_names = [x["id"] for x in graph["passes"]]
    verify(len(set(expected_names)) == len(expected_names), name + " distinct passes")
    verify(sorted(x["id"] for x in loaded["passes"]) == sorted(expected_names), name + " loaded passes")
    item.update(gpu=recounted, estimate=estimate,
                passes=[name + "." + p for p in expected_names])
    return item


def compare(report, actual, project):
    """Check the explicit forecast, never equate solver work to observed time."""
    gpu = dict(actual["gpu"], passes=len(actual["passes"]))
    forecast = dict(report["gpu"], passes=report["passes"])
    keys = ("stateBytes", "channelBytes")
    expected = dict(gpu, **{k: actual[k] for k in keys})
    estimated = dict(forecast, **{k: report[k] for k in keys})
    expected.update({"project." + k: v for k, v in project.items()})
    estimated.update({"project." + k: v for k, v in report["project"].items()})
    return {k: dict(forecast=estimated.get(k), actual=v) for k, v in expected.items()
            if estimated.get(k) != v}


# Published project limits in docs/extension-gpu.md, ABI 1. The charge
# includes init passes even when a particular frame does not issue them.
CEILING = dict(bytes=192 * 1024 * 1024, passes=128, invocations=134217728, vertices=16777216)


def check_limits(p, name, item, args, size):
    full = {k: CEILING[k] - v for k, v in size.items()}
    def cook(tag, used, **options):
        return p.call("plugin.cook", id=name, sha256=item["release"], method="budget",
                      args=dict(args, active=used), requestKey=name + "-edge-" + tag, **options)
    forecast = cook("full", full)["report"]["allocation"]
    verify(not compare(forecast, item, CEILING) and
           all(forecast["remaining"][k] == 0 for k in CEILING), "Full budget refused or mispriced")
    for k in full:
        cook(k, dict(full, **{k: full[k] + 1}), reject="active." + k)
    return dict(exact=CEILING, oneOverRejected=sorted(full))


def audit(p, locks, path):
    view = p.call("plugin.inspect")
    packages = {row["id"]: charges(row, locks[row["id"]]) for row in view["plugins"]}
    verify(len(view["plugins"]) == len(locks) and set(packages) == set(locks), "Package set")
    names = [v for item in packages.values() for v in item["passes"]]
    verify(sorted(view["gpuOrder"]["passes"]) == sorted(names), "Pass order missing, repeated or stale")
    cap = {k: sum(r["gpu"][k] for r in packages.values()) for k in ("bytes", "invocations", "vertices")}
    cap["passes"] = len(names)
    forecasts = {}
    wrong = {}
    for name, item in packages.items():
        spec = json.loads((ROOT / "plugins" / name / "plugin.json").read_bytes())
        tools = spec.get("authoring", {}).get("tools", {})
        if "budget" not in tools:
            continue
        # Model the rest of this exact installation as already present.
        size = dict(item["gpu"], passes=len(item["passes"]))
        others = {k: v - size[k] for k, v in cap.items()}
        args = dict(tools["budget"]["example"], active=others)
        result = p.call("plugin.cook", id=name, sha256=item["release"], method="budget",
                        requestKey="combined-budget-" + name, args=args)
        allocation = result["report"]["allocation"]
        forecasts[name] = dict(active=others, report=allocation)
        difference = compare(allocation, item, cap)
        if difference:
            wrong[name] = difference
        else:
            forecasts[name]["edges"] = check_limits(p, name, item, args, size)
    out = dict(revision=view["revision"], packages=packages, gpu=cap, forecasts=forecasts,
               differences=wrong, order=view["gpuOrder"], matches=not wrong)
    gb.write(path, out)
    verify(not wrong, "Authoring forecast does not match the installed allocation " + str(wrong))
    return out


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    if args.output.exists():
        cli.error("Choose a new report path")
    with gb.sandbox() as p:
        base = assemble.install(p, ALL, budgets=BUDGETS)
        locks = p.call("plugin.package.list")["lock"]
        data = audit(p, locks, args.output)
        verify(p.call("session.attach")["revision"] == base, "Forecast modified project")
        print(len(data["packages"]), "packages", data["gpu"])


if __name__ == "__main__":
    main()
