"""Exercise WebGPU resource specialization under live lighting and GPU extensions.

python3 -B tests/forward_features.py --engine target/release/engine --client target/client --browser
"""
import hashlib
import json
import runpy

import atmosphere
from engine_fixture import ROOT, fixture


def exercise(populated):
    name = "declared" if populated else "sparse"
    with fixture("forward-" + name) as (p, browser):
        revision = atmosphere.build_scene(p)
        env = dict(atmosphere.ENV)
        if populated:
            # Tint-only skies retain a distinct ambient response. A lamp with
            # its own depth map can temporarily lose its assignment at runtime.
            env["sky"] = dict(tint="#d2dcff", brightness=1.2, ambient=.87)
        else:
            env.pop("reflectionProbes")
            env.pop("atmosphere")
        changes = [dict(op="game.set", field="environment", value=env)]
        if populated:
            # Reuse the original two-by-two surface test data from models.py.
            tile = p.root / "assets" / "tile.tga"
            tile.parent.mkdir(exist_ok=True)
            tile.write_bytes(bytes.fromhex("000002000000000000000000020002001820 736454 51453b 51453b 736454"))
            revision = p.call("asset.import", base=revision, id="floor", path=str(tile),
                              settings=dict(kind="surface", slot=12), author="Engine tests",
                              license="Local fixture", distribute=True, requestKey="tile")["revision"]
            changes.append(dict(op="terrain.configure", value=dict(form="flat", water="dry",
                                surfaces=dict(ground={"material":"floor","meters":2.0}))))
            changes.append(dict(op="create", id="keyLight", at=[1., 3., 4.],
                                components={"Light": dict(color="#f9f4c9", lumens=360,
                                                          radius=12, shadow="map")}))
        revision = p.call("scene.patch", base=revision, ops=changes, requestKey="resources")["revision"]
        # Publish at tick one and release at tick five. The guest supplies the
        # same weather data whether or not there are declared volume cells.
        revision = atmosphere.install(p, revision, requestKey="field")["revision"]
        # Retain the diagnostic compute pass. Drop the visualization so the
        # readback is actual forward lighting.
        observer = runpy.run_path(str(ROOT / "tests/gpu-signals.py"))["guest"](True, True)
        observer["manifest"]["gpu"]["passes"].pop()
        observer["manifest"]["capabilities"].remove("gpu.render")
        observer["grants"].remove("gpu.render")
        revision = p.call("plugin.install", base=revision, requestKey="signals", **observer)["revision"]
        row = dict(scene=name, revision=revision)
        if p.client:
            app = p.export(revision)
            row.update(build=p.build, wasm=hashlib.sha256((app / "player_bg.wasm").read_bytes()).hexdigest())
            if browser:
                text = p.node("forward-features.mjs", app, name)
                row["profiles"] = json.loads(text.splitlines()[-1])
        return row


if __name__ == "__main__":
    tests = [exercise(False), exercise(True)]
    if tests[0].get("profiles"):
        assert tests[0]["wasm"] == tests[1]["wasm"]
    print(json.dumps(tests))
