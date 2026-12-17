"""Compile the published C11 compound reader and run it against the public ABI."""
import base64
import hashlib
import json
import shutil
import subprocess
from pathlib import Path

from compound import item, sources
from engine_fixture import fixture, sample


def verify(p):
    public = p.mcp("plugin.inspect", sdk="c")["host"]["simulation"]
    header = public["files"]["psy_v2.h"]
    (p.temp / "psy_v2.h").write_text(header)
    code = sample("compound", "c") + """
int32_t step(uint32_t token) {
    uint32_t ranges[16][4];
    if (token != psy_key("inspect")) return 1;
    int32_t n = read_parts(psy_key("sample"), ranges);
    if (n <= 0 || n > 16) return 2;
    psy_v2_result(psy_key("parts"), (uintptr_t)ranges, 4*n, 0, 0);
    return 0;
}
"""
    subprocess.run(["clang", "--target=wasm32-unknown-unknown", "-std=c11", "-Werror", "-ffreestanding",
                    "-Oz", "-mbulk-memory", "-c", "-x", "c", "-", "-o", "read.o"],
                   cwd=p.temp, input=code, text=True, check=True)
    linker = shutil.which("wasm-ld")
    if linker:
        link = [linker]
    else:
        lib = Path(subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip())
        link = [lib.parent / "bin" / "rust-lld", "-flavor", "wasm"]
    subprocess.run([*link, "--no-entry", "--strip-all", "--export-memory", "-z", "stack-size=16384",
                    "read.o", "-o", "read.wasm"], cwd=p.temp, check=True)
    guest = (p.temp / "read.wasm").read_bytes()

    base = p.call("session.attach")["revision"]
    gate = p.mcp("geometry.compound", revision=base, items=[item])["rows"][0]
    expected = [part[k] for part in gate["parts"] for k in ("firstVertex", "vertices", "firstTriangle", "triangles")]
    query = dict(mode="query", fuel=16000, results=dict(parts=dict(type="u32", count=len(expected))))
    caps = ["body.read", "body.mesh", "method.write"]
    manifest = dict(version="1.0.0", abi=2, profile="simulation-v2", targets=["headless", "web"],
                    limits=dict(memoryPages=4, fuel=40000, hostCalls=8, outputs=2),
                    capabilities=caps, imports=["psy_v2.body", "psy_v2.mesh", "psy_v2.result"],
                    simulation=dict(components=dict(ShapeReader=dict(fields={})), methods=dict(inspect=query)))
    p.call("plugin.install", base=base, id="index", manifest=manifest, grants=caps, requestKey="guest",
           wasm=base64.b64encode(guest).decode())
    case = dict(ticks=1, entities=sources(gate["centroid"]), calls=[dict(method="inspect", tick=1)])
    report = p.call("plugin.run", id="index", case=case)["report"]
    actual = report["methods"][0]["result"]["parts"]
    assert actual == expected, (actual,expected)
    return dict(host=hashlib.sha256(p.binary.read_bytes()).hexdigest(),
                guest=hashlib.sha256(guest).hexdigest(), header=hashlib.sha256(header.encode()).hexdigest(),
                ranges=[actual[i:i+4] for i in range(0,len(actual),4)])


if __name__ == "__main__":
    with fixture("compound-c11") as (project, _):
        print(json.dumps(verify(project), indent=2))
