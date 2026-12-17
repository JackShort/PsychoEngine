"""Inspect the installed guest ABI. Probe candidate operations independently."""
import json
from pathlib import Path
import sys

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT.parents[1]/"tools"))
import guestbuild as gb


def audit(p):
    api=p.call("plugin.inspect",sdk="rust")["host"]["simulation"]
    available={x["name"]:x["requires"] for x in api["imports"]}
    missing={}
    # Also retain an operation-specific diagnostic on older SDKs.
    for name,permission in [("navigation","navigation.read"),("move","controller.write"),
                            ("movement","controller.read")]:
        if "psy_v2."+name in available:
            continue
        wat=f"""(module
          (import "psy_v2" "{name}" (func (param i32 i32 i32 i32 i32) (result i32)))
          (memory (export "memory") 1)
          (func (export "step") (param i32) (result i32) i32.const 0))"""
        args=dict(id="access",base=p.base,dryRun=True,wat=wat,grants=[permission],
            manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",
              targets=["headless","web"],imports=["psy_v2."+name],capabilities=[permission],
              limits=dict(fuel=10000,memoryPages=2,hostCalls=4,outputs=1),
              simulation=dict(systems=["prePhysics"])))
        try:
            p.call("plugin.install",**args)
        except RuntimeError as failure:
            missing[name]=json.loads(failure.args[0][1])["message"]
        else:
            raise AssertionError("Review new "+name+" capability")
    controllers=api.get("controllers",{})
    if not missing:
        assert controllers["maxMovesPerStage"]>=256 and controllers["page"]>=32
        assert controllers["navigation"]["page"]>=128
    return dict(abi=api["abi"],imports=available,controllers=controllers,probes=missing)


if __name__=="__main__":
    with gb.sandbox() as p:
        print(json.dumps(audit(p),indent=2))
