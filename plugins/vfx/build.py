"""Build vfx release inputs. From engine/ run python3 -B plugins/vfx/build.py."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import render
import sys

BASE=Path(__file__).resolve().parent
CORE=BASE.parents[1]
sys.path.insert(0,str(CORE/"scripts"))
import release_env
TARGET=CORE/"target"/"vfx-cook"
TOOLS={
    "previewBirth":"Trace one seeded particle birth with no simulation advance. Supply expected digest, event and eventIndex for particleEvent.",
    "visibility":"Prepare private emitter and optional local row sweeps. Use describe topic visibility for frame-tagged measurement and limits.",
    "previewDisplay":"Evaluate one presentation program on a committed row with the CPU interpreter. This does not measure the GPU.",
    "list":"Show all editable example effects. Use plugin.documents to list saved project sources.",
    "resource":"Validate an independent shape, curve, gradient or vector field and get a canonical, pinned JSON artifact.",
    "read":"Read resolved values, parent information, compiled layout and stable source IDs.",
    "sample":"Evaluate an independent birth at any requested ages in O(1) time per sample, without advancing the simulation.",
    "inspect":"Plan a read-only runtime.query for this effect, with optional handle, parameters and particle rows.",
    "profile":"Interpret the observation returned by runtime.query or a render.sweep tile. Reject mismatched counters.",
    "sheet":"Prepare labelled shots across times, distances and parameter combinations for render.sweep.",
    "clip":"Validate a camera timeline for in-engine film rendering.",
    "bake":"Make a timed particle cache or plan a flipbook.",
    "describe":"Discover versioned stages, units, limits and examples.",
    "validate":"Compile a plan from a source document or preset, checking every typed operation.",
    "compose":"Link editable sources or presets into one library. Start members separately with their effect keys.",
    "create":"Create a canonical effect, returning source and compiled configuration.",
    "rebase":"Compare a local variant with its pinned and proposed parents. Only a conflict-free or resolved result emits a new plan.",
    "derive":"Pin a parent revision and apply named overrides to a new effect.",
    "patch":"Apply an atomic set of named field changes against a source hash.",
    "flatten":"Inline resolved fields and remove inheritance metadata.",
    "report":"Simulate the compiled particle plan at 60 Hz. Includes time series and losses.",
    "explain":"Diagnose a supplied observation with frame, tick and cumulative evidence. Omit observation for a fixed-step reference.",
    "baseline":"Retain matched reference measurements as a private artifact.",
    "check":"Check a compatible baseline against explicit numeric thresholds.",
    "diff":"Compare a before document with this source by field path.",
    "publish":"Make a portable local library artifact with content hashes. No upload."
}

def presentation():
    """Expose exactly the offline compiler's device layout in every dry run."""
    graph=render.build({"slots":2048},committed_rows=True,project_inputs=True)
    resources={}
    for k,row in graph["resources"].items():
        value={name:data for name,data in row.items() if name!="data"}
        if value["kind"]=="particles":value["bytes"]=value["capacity"]*64
        resources[k]=value
    frame=400+1200
    assert frame+sum(v["bytes"] for v in resources.values())==graph["budget"]["bytes"]
    passes=[]
    for item in graph["passes"]:
        op={k:v for k,v in item.items() if k in ("id","stage","lighting","vertices","instances","instanceRows","vertexRows","groups","workgroup")}
        op["reads"]=[v["resource"] for v in item["bindings"] if v.get("access")!="write"]
        op["writes"]=[v["resource"] for v in item["bindings"] if v.get("access") in ("readWrite","write")]
        passes.append(op)
    data=dict(version=1,uniformBytes=frame,reservations=graph["budget"],resources=resources,passes=passes,
        grants=sorted(render.grants()),lightLimit=dict(standard=16,compact=8),
        productVariant=graph["productVariant"],
        sharedScene={"materialIds":dict(bytesPerInternalPixel=4,format="r32uint",
            scope="Maximum shared across all passes and plugins. An absent surfaces product allows the host to omit this input.")},
        unmeasured=["GPU time","rasterized area","shared view copies","device alignment"])
    return graph,json.dumps(data,sort_keys=True,indent=2)+"\n"

def example(method):
    args={"preset":"waterfall"}
    if method in ("list","describe"):return {}
    if method=="resource":return dict(resource={"type":"curve","data":{"keys":[[0,1],[1,0]]}},target="opacityOverLife")
    if method=="compose":return {"id":"forge","members":[{"id":"river","preset":"waterfall"},{"id":"fire","preset":"campfire"}]}
    if method=="sample":return dict(preset="campfire",emitter="glow",seed=7,ordinal=0,ages=[0,10,15,40])
    if method=="inspect":return dict(args,particles=2)
    if method=="sheet":return dict(args,sweep=dict(flow=[.5,2]))
    if method in ("report","baseline","explain"):return dict(args,seconds=4,params={"flow":2})
    if method=="clip":return dict(args,seconds=1,clip={"fps":24})
    if method=="bake":return dict(args,seconds=1,cache={"count":30})
    if method in ("patch","derive"):
        import hashlib
        body=json.loads((BASE/"presets/waterfall.json").read_bytes())
        expected=hashlib.sha256(json.dumps(body,sort_keys=True,ensure_ascii=False,separators=(",",":")).encode()).hexdigest()
        change=dict(args,expected=expected,changes=[{"path":"emitters/spray/capacity","value":128}])
        if method=="derive":change["id"]="brook"
        return change
    if method in ("create","read","validate","publish"):return args
    # These calls consume artifacts, receipts or an observed frame. Their
    # runnable examples are multi-step Psychoscript programs.
    return None

def run(out):
    graph,receipt=presentation()
    graph_file=BASE/"cook/graph.json"
    if not graph_file.exists() or graph_file.read_text()!=receipt:
        graph_file.write_text(receipt)
    out=out.resolve()
    product=out/"bin"
    product.mkdir(parents=True,exist_ok=True)
    subprocess.run(["rustc",*release_env.flags(os.environ),"--edition","2024","--crate-type=cdylib","--target","wasm32-unknown-unknown",
        "-C","opt-level=3","-C","panic=abort","-C","link-arg=-zstack-size=65536","-C","strip=symbols",
        "sim/guest.rs","-o",product/"guest.wasm"],cwd=BASE,check=True)
    env=release_env.for_cargo(dict(os.environ,CARGO_TARGET_DIR=str(TARGET)),wasm=True,
        extra=["-C","link-arg=-zstack-size=8388608"])
    subprocess.run(["cargo","build","--locked","--target","wasm32-unknown-unknown","--release"],cwd=BASE/"cook",env=env,check=True)
    shutil.copyfile(TARGET/"wasm32-unknown-unknown/release/vfx_cook.wasm",product/"cook.wasm")
    for file in ["guest.wasm","cook.wasm"]:release_env.verify(product/file)
    info=json.loads(subprocess.check_output(["cargo","metadata","--format-version=1","--no-deps","--offline","--locked"],cwd=BASE/"cook"))
    # Package-only showcase revision. The cooker and its lock stay at 0.12.0.
    cooker=next(p["version"] for p in info["packages"] if p["name"]=="vfx-cook")
    version="0.12.3" if cooker=="0.12.0" else cooker
    manifest=json.loads((BASE/"sim/manifest.json").read_bytes())
    manifest.update(abi=2,profile="simulation-v2",version=version,targets=["headless","web"],
        capabilities=sorted(set(manifest["capabilities"]+render.grants())),gpu=graph)
    files=["README.md","tests/cases.json","LICENSE","THIRD-PARTY-NOTICES.txt",
           *(p.relative_to(BASE).as_posix() for p in sorted((BASE/"examples").rglob("*.psy"))),*manifest["gpu"]["shaderFiles"].values(),
           *("presets/"+p.name for p in sorted((BASE/"presets").glob("*.json")))]
    if out!=BASE:
        for f in set(files):
            (out/f).parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(BASE/f,out/f)
    tools={k:dict(entry="bin/cook.wasm",description=v,inputs=["application/json","image/png","application/octet-stream"],
        outputs=["application/json","application/octet-stream","image/png"],
        limits=dict(fuel=1000000000,memoryPages=1024),
        **({"example":example(k)} if example(k) is not None else {})) for k,v in TOOLS.items()}
    meta=dict(schema=1,id="vfx",version=manifest["version"],engine=">=0.1.0, <0.3.0",title="Programmable visual effects",
        description="Editable multi-emitter systems with deterministic simulation, in-game controls and WebGPU presentation.",
        targets=manifest["targets"],license="MIT",permissions=manifest["capabilities"],dependencies={},
        capabilities=["particles.simulate","vfx.author","vfx.inspect","vfx.render"],resources=manifest["limits"],
        docs="README.md",examples=["examples/probe.psy"],tests=["tests/cases.json"],
        files=sorted(set(files+["bin/cook.wasm","bin/guest.wasm"])),
        wasm=dict(entry="bin/guest.wasm",manifest=manifest),authoring=dict(version=1,tools=tools))
    (out/"plugin.json").write_text(json.dumps(meta,indent=2)+"\n")
    return meta

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--out",type=Path,default=BASE)
    run(p.parse_args().out)
