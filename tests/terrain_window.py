"""Export a moving height grid. Run the matching .mjs against this folder.
With --film, additionally render a fixed-tick out-of-order sequence in this project.
"""
import argparse
import json
from pathlib import Path

from engine_fixture import Project


def token(name):
    h = 2166136261
    for byte in name.encode():
        h = ((h ^ byte) * 16777619) & 0xffffffff
    return h


# Use a high nonzero byte offset. A skipped publish, a repeated pair, a jump
# beyond the overlap, and an empty publish all have distinct meanings.
WAT = f"""(module
  (import "psy_v2" "publish" (func $pub (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "state_ptr") (result i32) i32.const 1024)
  (func (export "step") (param i32) (result i32) (local $t i32)
    i32.const 1024 i32.load i32.const 1 i32.add local.set $t
    i32.const 1024 local.get $t i32.store
    local.get $t i32.const 3 i32.eq if i32.const 0 return end
    i32.const 612 f32.const 0 f32.store
    i32.const 616 f32.const 0 f32.store
    local.get $t i32.const 1 i32.eq if
      i32.const 612 f32.const 1 f32.store
    end
    local.get $t i32.const 2 i32.eq local.get $t i32.const 4 i32.eq i32.or if
      i32.const 612 f32.const 2 f32.store
      i32.const 616 f32.const -1 f32.store
    end
    local.get $t i32.const 5 i32.eq if
      i32.const 612 f32.const -260 f32.store
      i32.const 616 f32.const 120 f32.store
    end
    local.get $t i32.const 7 i32.eq if
      i32.const 612 f32.const -1 f32.store
      i32.const 616 f32.const 3 f32.store
    end
    i32.const {token('sea')} i32.const 0
    i32.const 0 i32.const 620 local.get $t i32.const 6 i32.eq select
    i32.const 0 i32.const 0 call $pub drop
    i32.const 0))"""

COMPUTE = """
@compute @workgroup_size(1) fn cs_main() {
    measured[0] = heights[0];
    measured[1] = heights[32896];
    measured[2] = heights[65535];
    measured[3] = f32(oe.ids.x);
    measured[4] = cpu[153];
    measured[5] = cpu[154];
}
"""
POST = """
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn fs_main()->@location(0) vec4f {
    return vec4f(vec3f(samples[1]/64.),1.);
}
"""


def graph():
    cells = dict(kind="terrain", origin=[-64, -64], extent=[256, 256], spacingMm=500,
                 originChannel=dict(id="sea", offsetBytes=612, format="f32"))
    channels = dict(kind="buffer", bytes=620, format="f32", channel="sea")
    resources = dict(grid=cells, packet=channels, samples=dict(kind="buffer", bytes=24, format="f32"))
    compute = dict(id="sample", stage="compute", source=COMPUTE, groups=[1]*3, workgroup=[1]*3,
                   bindings=[dict(resource="grid", name="heights"), dict(resource="packet", name="cpu"),
                             dict(resource="samples", name="measured", access="readWrite")])
    post = dict(id="present", stage="post", vertices=3, depth="none", source=POST,
                bindings=[dict(resource="samples", name="samples")])
    gpu = dict(abi=1, resources=resources, budget=dict(bytes=263188, invocations=1, vertices=3),
               passes=[compute, post])
    caps = ["channel.write", "gpu.terrain", "gpu.frame", "gpu.channels", "gpu.compute", "gpu.render", "gpu.storage"]
    manifest = dict(abi=2, profile="simulation-v2", version="1.0.0", targets=["headless", "web"],
                    imports=["psy_v2.publish"], capabilities=caps, gpu=gpu,
                    limits=dict(fuel=10000, memoryPages=1, hostCalls=2, outputs=1),
                    simulation=dict(systems=["postPhysics"], stateBytes=4, channels=dict(sea=dict(maxBytes=620))))
    return dict(id="walker", wat=WAT, manifest=manifest, grants=caps)


def prepare(args, out):
    out.mkdir(parents=True)
    p = Project(args, out)
    field = dict(origin=[-64, -64], spacing=128, columns=2, rows=2, cm=[0, 1600, 3200, 4800])
    ops = [dict(op="game.set", field="play", value=dict(sdk={"version": 1}, controls=dict(move=False, look=False))),
           dict(op="terrain.configure", value=dict(form="flat", water="dry", field=field)),
           dict(op="script.set", id="game", source="return {step(){}}")]
    rev = p.call("scene.patch", base=p.call("session.attach")["revision"], ops=ops, requestKey="recipe")["revision"]
    installed = p.call("plugin.install", **graph(), base=rev, requestKey="install")
    p.export(installed["revision"])
    (out/"window.json").write_text(json.dumps(dict(build=p.build, export=p.dist.relative_to(out).as_posix())))
    print("Verified", p.build, flush=True)
    return p


def film(p, out):
    ticks = [7, 2, 5, 6, 2, 7, 1, 4, 5]
    expected = {1: 24.0625, 2: 24, 4: 24, 5: 31, 6: 24, 7: 24.3125}
    shots = [dict(id="shot"+str(i), range=[i, i+1], camera="game", startTick=t, speed=0, muteEvents=True)
             for i, t in enumerate(ticks)]
    seq = dict(version=1, title="Window", fps=[60, 1], shots=shots, shutter=0)
    plan = p.call("film.plan", sequence=seq, build=p.build, preset="preview", width=192, height=128,
                  warmup=0, temporal=1, spatial=1, rays=4, outputs=["png"], pluginHistory="ticks",
                  requestKey="plan")["plan"]
    job = p.wait_job(p.call("film.render", plan=plan, requestKey="render")["id"])
    assert job["state"] == "succeeded", str(job)[:1900]
    assert p.call("film.verify", plan=plan)["valid"]
    root = p.root/job["result"]["root"]
    rows = []
    for file in sorted((root/"frames").glob("*.json")):
        frame = int(file.stem)
        schedule = p.call("film.schedule", plan=plan, frame=frame)
        tick = schedule["rows"][0]["tick"]
        beauty = json.loads(file.read_text())["reports"]["beauty"]
        value = beauty["linear"]["mean"]
        assert schedule["matchesReceipt"] and tick == ticks[frame]
        assert abs(value - expected[tick]/64) < 0.0005, (tick, value, expected[tick]/64)
        rows.append(dict(frame=frame, tick=tick, linear=value, expected=expected[tick]/64))
    assert len(rows) == len(ticks)
    (out/"film.json").write_text(json.dumps(dict(build=p.build, verified=True, frames=rows), indent=2))
    print("Matched fixed-tick waterline probe", ticks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--film", action="store_true")
    parser.set_defaults(client=None, trace=Path("unused"))
    args = parser.parse_args()
    out = args.out.resolve()
    project = prepare(args, out)
    if args.film:
        film(project, out)
