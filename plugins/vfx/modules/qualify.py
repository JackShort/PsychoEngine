"""Author the generated particle kernel using a supplied, immutable public SDK.
Run the Rust module test first with VFX_MODULE_RECORD set to a JSON output path.
"""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import uuid


def manifest(record):
    row = record["report"]
    assert row["ir"] == "VIR1" and row["id"] == "cool"
    assert row["initial"] == [1, 0, 0, 0]
    body = """
@compute @workgroup_size(1) fn cs_main() {
    var particle: VfxParticle;
    particle.life=3.0;
    var prior=u32(probe[0].y);
    particle.attrs.x=probe[0].x;
    particle.tint=probe[1];
    if((oe.ids.w & 1u)!=0u || prior==0u){
        particle.attrs.x=1.0;
        prior=0u;
    }
    // This diagnostic deliberately catches up at most four ticks per
    // invocation. Carrying the actual tick allows detection of lost work.
    // oe:repeat 4 k
    if(prior<oe.ids.x){
        particle=FUNCTION(particle,1.0/60.0);
        prior+=1u;
    }
    // oe:end
    probe[0]=vec4f(particle.attrs.x,f32(prior),f32(oe.ids.x),f32(oe.ids.z));
    probe[1]=particle.tint;
}
"""
    source = row["wgslTypes"] + row["wgsl"] + body.replace("FUNCTION", row["function"])
    abi = dict(abi=1, budget=dict(bytes=432, invocations=1, vertices=0),
               resources={"state": dict(kind="buffer", format="vec4f", bytes=32)},
               passes=[dict(id="cool", stage="update", groups=[1,1,1], workgroup=[1,1,1],
                            bindings=[dict(name="probe", resource="state", access="readWrite")],
                            source=source)])

    return dict(version="1.0.0", abi=2, profile="simulation-v2",
                targets=["headless","web"], imports=[],
                limits=dict(fuel=0, memoryPages=0, hostCalls=0, outputs=0),
                capabilities=["gpu.frame","gpu.storage","gpu.compute"], gpu=abi)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    sdk, folder = args.sdk.resolve(), args.out.resolve()
    folder.mkdir(exist_ok=False, parents=True)
    record = json.loads(args.reference.read_text())
    definition = manifest(record)
    template = sdk/"tests"/"fixtures"
    for ext in [".psy",".game.psy"]:
        (folder/("cool"+ext)).write_bytes((template/("extension-grid"+ext)).read_bytes())
    (folder/"cool.data.json").write_text(json.dumps(definition))
    subprocess.run([sys.executable, str(sdk/"scripts"/"author.py"), str(folder/"cool.psy"),
                    "--preview", "--engine", str(sdk/"engine"), "--out", str(folder)], check=True)
    report = json.loads((folder/"author.json").read_text())
    sys.path.insert(0, str(sdk/"scripts"))
    from author import Client
    client = Client(sdk/"engine", folder/"state")
    client.session = report["session"]
    pinned = client("plugin.inspect", id="resonance")
    assert pinned["revision"] == report["revision"]
    invalid = copy.deepcopy(definition)
    invalid["gpu"]["passes"][0]["source"] += "\nfn broken() { let a:vec4f = 7u; }"

    try:
        client("plugin.install", id="resonance", base=report["revision"], manifest=invalid,
               grants=definition["capabilities"], wasm="", requestKey=str(uuid.uuid4()))
    except RuntimeError as exc:
        error = str(exc)
        if "wgsl" not in error.lower() and "shader" not in error.lower():
            raise
    else:
        raise AssertionError("invalid WGSL was accepted")
    assert client("session.attach")["revision"] == report["revision"]
    assert client("plugin.inspect", id="resonance")["plugins"] == pinned["plugins"]
    assert client("build.verify", build=report["build"])["manifestSha256"] == report["verification"]["manifestSha256"]
    shader = definition["gpu"]["passes"][0]["source"].encode()
    snapshot = dict(sdk=sdk.name, build=report["build"], revision=report["revision"],
                    manifestSha256=report["verification"]["manifestSha256"],
                    shaderSha256=hashlib.sha256(shader).hexdigest(),
                    invalidShaderRejected=True, revisionUnchanged=True, cpu=record["samples"],
                    absoluteTolerance=0.00001)
    (folder/"reference.json").write_text(json.dumps(snapshot,indent=2)+"\n")
    print("verified",report["build"],"invalid WGSL refused")


if __name__=="__main__":
    main()
