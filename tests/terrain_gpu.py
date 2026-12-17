"""Verify terrain samples in live GPU resources against known void and flat levels."""
import argparse
import base64
import json
from pathlib import Path
import struct
import subprocess
import sys

from gpu_fixture import Client, key, record, root

# Include (-7,4) and both corners of a 256 x 256 grid.
POINTS = [0, 1, 256, 136 * 256 + 114, 128 * 256 + 128, 65535]
MISSING = -10_000_000
SHADER = """
@compute @workgroup_size(6) fn cs_main(@builtin(global_invocation_id) i:vec3u) {
    let points = array<u32,6>(POINTS);
    let idx = points[i.x];
    samples[i.x] = height[idx];
    samples[i.x+6u] = rawHeight[idx];
}
""".replace("POINTS", ",".join(f"{n}u" for n in POINTS))


def manifest():
    doc = json.loads((root/"tests/fixtures/extension-grid.data.json").read_bytes())
    terrain = dict(kind="terrain", origin=[-64, -64], extent=[256, 256], spacingMm=500)
    bindings = [dict(resource=r, name=r, access="read") for r in ("height", "rawHeight")]
    bindings.append(dict(resource="samples", name="samples", access="readWrite"))
    probe = dict(id="sampleGrid", stage="compute", source=SHADER, bindings=bindings,
                 groups=[1, 1, 1], workgroup=[6, 1, 1])
    doc["capabilities"] = ["gpu.compute", "gpu.storage", "gpu.frame", "gpu.terrain"]
    doc["gpu"] = dict(abi=1, budget=dict(bytes=525312, invocations=6, vertices=0),
                      resources=dict(height=dict(terrain, missingElevationMm=MISSING), rawHeight=terrain,
                                     samples=dict(kind="buffer", format="f32", bytes=48)),
                      passes=[probe])
    return doc


def prepare(out, form, engine):
    out.mkdir(parents=True)
    template = root/"tests/fixtures"
    source = (template/"extension-grid.psy").read_text()
    edit = 'ops.push({op:"terrain.configure",value:{form:"' + form + '",water:"dry"}})\n'
    assert source.count("const edit=") == 1
    (out/"terrain.psy").write_text(source.replace("const edit=", edit + "const edit="))
    (out/"terrain.game.psy").write_bytes((template/"extension-grid.game.psy").read_bytes())
    record(out/"terrain.data.json", manifest())
    subprocess.run([sys.executable, "-B", root/"scripts/author.py", out/"terrain.psy",
                    "--engine", engine, "--out", out], check=True, cwd=root)


def verify(out, form, engine, profile):
    report = json.loads((out/"author.json").read_bytes())
    c = Client(engine, out/"state")
    c.session = report["session"]
    runtime = c("runtime.open", build=report["build"], profile=profile, controls=True,
                width=640, height=360, requestKey=key())["instance"]
    try:
        reader = c("runtime.attach", instance=runtime, requestKey=key())["attachment"]
        controller = c("runtime.attach", instance=runtime, access="control", requestKey=key())["attachment"]
        c("runtime.input", attachment=controller, requestKey=key(),
          actions=[dict(type="press", key="Enter"), dict(type="wait", ms=250)])
        q = dict(attachment=reader, parts=["renderer", "passes"],
                 gpuRanges=[dict(plugin="resonance", resource="samples", x=0, y=0, width=48, height=1)])
        observations = []
        for mode in ("runtime.query", "runtime.capture"):
            source = 'return await call("runtime.query",ctx.input)'
            if mode == "runtime.capture":
                source = 'return await call("runtime.capture",{...ctx.input,requestKey:ctx.task})'
            result = c("script.run", input=q, source=source, requestKey=key())["result"]
            sample = result["gpuRanges"][0]
            assert result["build"] == report["build"] and result["instance"] == runtime
            assert (sample["gpuFrame"], sample["tick"]) == (result["stamp"]["gpuFrame"], result["stamp"]["tick"])
            assert "plugin.resonance.sampleGrid" in result["passes"]["names"]
            values = list(struct.unpack("<12f", base64.b64decode(sample["data"], validate=True)))
            assert values[6:] == [0.] * 6, values
            assert values[:6] == [MISSING / 1000 if form == "void" else 0.] * 6, values
            observations.append(dict(mode=mode, tick=sample["tick"], frame=sample["gpuFrame"], values=values))
        record(out/f"{profile}.json", dict(form=form, build=report["build"],
               profile=profile, indices=POINTS, samples=observations))
        print(form, profile, report["build"], len(observations), "matched GPU reads", flush=True)
    finally:
        c("runtime.close", instance=runtime, requestKey=key())


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("--engine", required=True, type=Path)
    p.add_argument("--phase", choices=("prepare", "standard", "compact", "all"), default="all")
    args = p.parse_args()
    for kind in ("void", "flat"):
        directory = args.output.resolve()/kind
        if args.phase in ("prepare", "all"):
            prepare(directory, kind, args.engine.resolve())
        for tier in ("standard", "compact"):
            if args.phase in ("all", tier):
                verify(directory, kind, args.engine.resolve(), tier)
