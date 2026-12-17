"""Compare complete component arrays through native, MCP and exported Wasm.
Run with --engine "$ENGINE_HOME/pe" --trace "$ENGINE_HOME/target/debug/examples/trace".
"""
import argparse
import base64
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from engine_fixture import ROOT, Project
from extensions_header import header

COUNTS = [0, 18, 2, 1, 0, 336, 12, 32]


def expected(tick):
    n = COUNTS[tick % 8]
    return [[tick, x, -tick-x] for x in range(n)] + [[0, 0, 0]] * (336-n)


def check(args, folder, short):
    folder.mkdir()
    p = Project(args, folder)
    api = p.mcp("plugin.inspect", sdk="rust")["host"]["simulation"]
    names = {r["name"]: r["requires"] for r in api["imports"]}
    assert names["psy_v2.set_prefix"] == names["psy_v2.set"] == "components.write"
    sdk = folder/"sdk"
    sdk.mkdir()
    for file in ("mod.rs", "types.rs"):
        (sdk/file).write_text(api["files"][file])
    cpp = p.call("plugin.inspect", sdk="c")["host"]["simulation"]["files"]["psy_v2.h"]
    assert cpp == header() and "psy_set_prefix(" in cpp
    (sdk/"psy_v2.h").write_text(cpp)
    if shutil.which("clang"):
        text = """#include "psy_v2.h"
            int32_t write_rows(uint32_t id, const float* rows, uint32_t n) {
                return psy_set_prefix(id, psy_key("Contacts"), psy_key("points"), PSY_RANGE_VEC3, rows, n);
            }
        """
        for lang, spec in [("c", "c11"), ("c++", "c++11")]:
            subprocess.run(["clang", "-Wall", "-Werror", "-fsyntax-only", "-std="+spec,
                            "-x", lang, "-"], cwd=sdk, input=text, text=True, check=True)
    shutil.copyfile(ROOT/"tests/fixtures/extension-prefix.rs", folder/"probe.rs")
    subprocess.run(["rustc", "--target", "wasm32-unknown-unknown", "--edition", "2024", "--crate-type=cdylib",
                    "-C", "panic=abort", "-C", "opt-level=s", "-C", "link-arg=-zstack-size=65536",
                    "-C", "strip=symbols", *([] if short else ["--cfg", "full"]), "probe.rs",
                    "-o", "guest.wasm"], cwd=folder, check=True)
    imports = ["psy_v2.frame", "psy_v2.set_prefix" if short else "psy_v2.set", "psy_v2.get_range"]
    grants = sorted({names[i] for i in imports})
    sim = dict(systems=["prePhysics"],
               components={"Contacts": dict(fields={"points": dict(type="vec3", count=336)})})
    spec = dict(abi=2, version="1.0.0", profile="simulation-v2", targets=["headless", "web"],
                imports=imports, capabilities=grants, simulation=sim,
                limits=dict(fuel=500000, memoryPages=4, hostCalls=3, outputs=1))
    plugin = dict(id="readings", manifest=spec, grants=grants,
                  wasm=base64.b64encode((folder/"guest.wasm").read_bytes()).decode())
    rev = p.call("plugin.install", base=p.call("session.attach")["revision"], **plugin, requestKey="guest")["revision"]
    result = []
    for t in range(1, 9):
        case = dict(ticks=t, entities=[dict(id="probe", components={"Contacts": {}})])
        r = p.call("plugin.run", id="readings", case=case)["report"]
        assert r["entities"]["probe"]["components"]["Contacts"]["points"] == expected(t)
        cost = r["hooks"][-1]["prePhysics"]
        rows = COUNTS[t % 8] if short else 336
        assert cost["outputs"] == 1 and cost["hostCalls"] == 3
        assert cost["transferBytes"] == 20+24+rows*12, cost
        assert cost.get("zeroFillBytes", 0) == (336-rows)*12
        result.append(dict(tick=t, active=COUNTS[t % 8], cost=cost))
    if args.host_only:
        return dict(samples=result)
    return exercise(p, rev, result)
def exercise(p, rev, samples):
    ext = {"readings": {"Contacts": {}}}
    ops = [dict(op="game.set", field="play.sdk", value={"version": 1}),
           dict(op="script.set", id="game", source="return {step(){}}"),
           dict(op="create", id="probe", at=[0, 2, 0], components={"Extensions": ext})]
    revision = p.call("scene.patch", base=rev, ops=ops, requestKey="bind")["revision"]
    p.export(revision)
    run = p.call("run.start", revision=revision, seat=0, requestKey="play")["run"]

    def advance(t, end, key):
        return p.call("run.step", run=run, expectedTick=t, ticks=end-t, requestKey=key)["digest"]

    first = advance(0, 5, "first")
    snap = p.call("run.snapshot", run=run, expectedTick=5, requestKey="snapshot")["snapshot"]
    final = advance(5, 64, "finish")
    p.call("run.restore", run=run, snapshot=snap, expectedTick=64, requestKey="restore")
    assert advance(5, 64, "repeat") == final
    parity = p.compare(run)
    assert "Compared 65 states" in parity
    p.call("run.stop", run=run, expectedTick=64, requestKey="stop")
    return dict(samples=samples, build=p.build, first=first, final=final, parity=parity, restored=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--trace", type=Path, default=ROOT/"target/debug/examples/trace")
    parser.add_argument("--host-only", action="store_true")
    parser.set_defaults(client=None)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="prefix-") as tmp:
        output = {key: check(args, Path(tmp)/key, key == "prefix") for key in ("full", "prefix")}
        # A change to the module changes its independent lock. Native and
        # Wasm must match exactly within each project.
        print(json.dumps(output, indent=2))
