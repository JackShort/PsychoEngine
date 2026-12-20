"""Run the actual coast passes in the SDK WebGPU harness.

Set ENGINE_HOME, ENGINE and the browser environment as in the SDK examples.
python3 -B tests/coast.py NEW_OUTPUT_DIRECTORY
A single sealed test build runs five identical graphs. Four controls each
remove only one source. Calibrated inputs substitute for the full FFT, vessel
guest and terrain import, leaving production shader code and cadence intact.
"""
import argparse
import json
import os
import subprocess
import sys
from hashlib import sha256
from pathlib import Path

HERE = Path(__file__).resolve().parent
SDK = Path(os.environ["ENGINE_HOME"]).resolve()
sys.path[:0] = [str(HERE.parent), str(SDK / "tests/plugins")]
from coast import _solver
from plugin_packages import CLI

PLANE = """
fn waves(p:vec2f)->vec4f {
    let t = oe.clock.z;
    if (t<12.) {
        // Two rows 40 m apart have identical phase and unmodified gradients.
        let k = sea[2].xy * (6.283185307/sea[2].w);
        let omega = sqrt(9.81*length(k));
        let phase = dot(k,p)-omega*t;
        let a = sea[2].z;
        return vec4f(a*sin(phase),-omega*a*cos(phase),a*cos(phase)*k);
    }
    if (t>=32. && t<37.) {
        // A local steep wave packet keeps moving while whitecap production
        // is switched off at t=35 s. The current stays on for the rest.
        let v = p-vec2f(22.,-32.);
        let a = .66*exp(-dot(v,v)*.032);
        let phase = 1.2*p.x-3.43*t;
        let h = a*sin(phase);
        return vec4f(h,-3.43*a*cos(phase),vec2f(1.2*a*cos(phase),0.)-.064*h*v);
    }
    return vec4f(0.);
}
"""
CONTROLS = {"": 0, "noWhite": 1, "noSurf": 2, "noHull": 4, "noImpulse": 8}


def graph():
    gpu = _solver([], PLANE)
    gpu["resources"].update(sea=dict(kind="buffer", format="vec4f", bytes=46*16),
                            bed=dict(kind="buffer", format="f32", bytes=256*256*4))
    gpu["shaders"]["coastInputs"] = (HERE/"coast_fixture.wgsl").read_text()
    resources, passes = {}, []
    count = 0
    for label, removed in CONTROLS.items():
        resources.update({label+k: v for k, v in gpu["resources"].items()})
        driver = dict(id="coastInputs", stage="update", shader="coastInputs", params=[511^removed,0,0,0],
                      workgroup=[8,8,1], groups=[32,32,1],
                      bindings=[dict(resource=k,name=k,access="readWrite") for k in ("bed","sea")])
        for stage in [driver, *gpu["passes"]]:
            bindings = [dict(b,resource=label+b["resource"]) if b["resource"] in gpu["resources"] else b
                        for b in stage["bindings"]]
            passes.append(dict(stage,id=label+stage["id"],bindings=bindings))
            count += 256**2
    memory = 400 + sum(r["bytes"] if "bytes" in r else 8*256**2 for r in resources.values())
    return dict(abi=1, shaders=gpu["shaders"], resources=resources, passes=passes,
                budget=dict(bytes=memory, invocations=count, vertices=0))


def build(out):
    out.mkdir(parents=True)
    binary = Path(os.environ.get("ENGINE", SDK/"target/release/engine")).resolve()
    c = CLI(binary, out)
    project = out/"project"
    base = c.open(project)
    rev = c("scene.patch",True,base=base,ops=[
        dict(op="terrain.configure",value=dict(form="flat",water="dry")),
        dict(op="script.set",id="game",source="function step(f){return {}} return {step}")])["revision"]
    caps = ["gpu.frame","gpu.storage","gpu.compute"]
    gpu = graph()
    manifest = dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                    imports=[],capabilities=caps,limits=dict(fuel=0,memoryPages=0,hostCalls=0,outputs=0),gpu=gpu)
    rev = c("plugin.install",True,base=rev,id="coasttest",manifest=manifest,grants=caps,wasm="")["revision"]
    queued = c("build.create",True,revision=rev)
    done = c("job.wait",job=queued["id"],timeoutMs=180000)
    assert done["state"] == "succeeded", done
    ident = done["build"]
    c("build.verify",build=ident)
    c("export.web",True,build=ident,path="dist/test")
    hashes = {k:sha256(v.encode()).hexdigest() for k,v in gpu["shaders"].items()}
    evidence = dict(build=ident,engineSHA256=sha256(binary.read_bytes()).hexdigest(),
                    playerSHA256=sha256((SDK/"target/client/player_bg.wasm").read_bytes()).hexdigest(),
                    shaders=hashes,removedBits=CONTROLS,budget=gpu["budget"])
    (out/"fixture.json").write_text(json.dumps(evidence,indent=2)+"\n")
    print("Built",ident,flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out",type=Path)
    parser.add_argument("--build-only",action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    build(out)
    if not args.build_only:
        subprocess.run(["node",HERE/"coast.mjs",out],check=True)
