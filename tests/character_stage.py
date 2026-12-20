"""Light stage for skin and hair. Fixed cameras, ticks and lights on any engine build.

Import one or more character GLBs into an isolated project, light them with
named rigs and save matched frames. Run it once per engine build and compare
the two folders: the scene, tick, lens and resolution are the same.

python3 -B tests/character_stage.py --engine ./pe --out target/stage/after \
    --settings /path/to/engine_settings.py hero=/path/to/Hero.glb

`--settings` names a Python file with `import_settings(gltf) -> dict`, the
settings object for `asset.import`. Without it the GLB imports as authored.
`--export` also seals the stage under its first rig and writes a web build,
which tests/character-skin.mjs draws with renderer features on and off.
"""
import argparse
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import time

SPACING = 40.0          # metres between solo stages, beyond any rig lamp
PARTY = (0.0, -400.0)   # centre of the group seen from the play camera
LIFT = 0.25             # stage floors stand clear of the template's terrain

# Each rig replaces the environment and the lamps. Lamp positions are offsets
# from a character's feet in metres, with the character facing +Z.
SUN_FRONT = [-0.45, 0.62, 0.64]
RIGS = {
    # Overcast-bright snow: high sun over a white ground that fills from below.
    "snow": dict(env=dict(sun=SUN_FRONT, sunStrength=3.4, clouds=0.12, fog=0.05, exposure=1.0),
                 ground="#e8ecf0", lamps=[]),
    # Night with one warm flame to the front and right at face height.
    "fire": dict(env=dict(sun=[0.2, 0.3, -0.93], sunStrength=0.03, clouds=0.0, fog=0.0, exposure=1.0,
                          sky=dict(tint="#8fa6c8", brightness=0.035, ambient=0.6)),
                 ground="#4a4540",
                 lamps=[dict(at=[0.75, 0.9, 0.85], color="#ff8a3c", lumens=520, radius=7, shadow="map")]),
    # Low sun behind the head and towards the lens.
    "back": dict(env=dict(sun=[0.28, 0.36, -0.89], sunStrength=4.4, clouds=0.0, fog=0.0, exposure=1.0),
                 ground="#6d6f72", lamps=[]),
}
# A torch carried around the head while the sun stays where it is.
TORCH_STEPS = 6
for step in range(TORCH_STEPS):
    turn = -0.9 + 1.8 * step / (TORCH_STEPS - 1)   # radians either side of the lens axis
    RIGS[f"torch{step}"] = dict(
        env=dict(sun=SUN_FRONT, sunStrength=0.9, clouds=0.0, fog=0.0, exposure=1.0),
        ground="#6d6f72",
        lamps=[dict(at=[1.1 * math.sin(turn), 0.97, 1.1 * math.cos(turn)], color="#ffa25a",
                    lumens=420, radius=6, shadow="map")])

# Lenses relative to the feet. Heights scale with the character.
VIEWS = {
    "portrait": dict(eye=[0.0, 0.935, 0.62], target=[0.0, 0.93, 0.0], fov=30, scale=(False, True, False)),
    "profile": dict(eye=[0.62, 0.935, 0.12], target=[0.0, 0.93, 0.0], fov=30, scale=(False, True, False)),
    "dialogue": dict(eye=[0.3, 0.9, 1.9], target=[0.0, 0.84, 0.0], fov=32, scale=(False, True, False)),
    # Down onto the crown and parting, where a lock turns through the highlight.
    "crown": dict(eye=[0.18, 1.2, 0.5], target=[0.0, 0.95, 0.02], fov=30, scale=(False, True, False)),
    "nape": dict(eye=[-0.25, 0.98, -0.62], target=[0.0, 0.9, 0.0], fov=30, scale=(False, True, False)),
    # Near enough for light to spread under the skin across several pixels.
    "cheek": dict(eye=[0.12, 0.925, 0.3], target=[0.03, 0.915, 0.07], fov=22, scale=(False, True, False)),
    # The ear from the front, for light that crosses it from behind.
    "ear": dict(eye=[0.27, 0.93, 0.33], target=[0.075, 0.925, -0.005], fov=18, scale=(False, True, False)),
}
# The game camera sits 16 to 26 m from the party.
PLAY = {"play16": 16.0, "play21": 21.0, "play26": 26.0}


class Engine:
    def __init__(self, launcher, state, client=None):
        self.binary = Path(launcher).resolve()
        self.env = dict(os.environ, ENGINE_STATE=str(Path(state).resolve()), HEADLESS="1")
        for key in ("ENGINE_SOCKET", "ENGINE_HOME"):
            self.env.pop(key, None)
        if client:
            # A bare engine binary with a chosen player: the same layout the
            # launcher gives, built from this checkout's web runtime.
            root = Path(__file__).resolve().parents[1]
            home = Path(state).resolve().parent / "home"
            (home / "target").mkdir(parents=True, exist_ok=True)
            link = home / "target" / "client"
            if not link.exists():
                link.symlink_to(Path(client).resolve(), target_is_directory=True)
            for folder in ("web", "tests", "tools"):
                if not (home / folder).exists():
                    (home / folder).symlink_to(root / folder, target_is_directory=True)
            self.env["ENGINE_HOME"] = str(home)
        self.session = None
        self.count = 0

    def call(self, op, timeout=900, **params):
        if self.session:
            params["session"] = self.session
        proc = subprocess.run([str(self.binary), op, json.dumps(params)], text=True, env=self.env,
                              capture_output=True, timeout=timeout, cwd=str(self.binary.parent))
        if proc.returncode:
            raise RuntimeError(f"{op}: {proc.stdout[:2400]} {proc.stderr[:900]}")
        return json.loads(proc.stdout)

    def key(self, tag):
        self.count += 1
        return f"{tag}-{self.count}"


def read_gltf(path):
    data = Path(path).read_bytes()
    if data[:4] != b"glTF":
        return {}, data
    return json.loads(data[20:20 + int.from_bytes(data[12:16], "little")]), data


def lens(view, at, height):
    def place(v):
        return [at[0] + v[0], LIFT + v[1] * height, at[1] + v[2]]
    return dict(eye=place(view["eye"]), target=place(view["target"]), fov=view["fov"])


def play_lens(reach):
    # 52 degrees down from the horizon, the usual tactical pitch.
    return dict(eye=[PARTY[0], LIFT + reach * 0.79, PARTY[1] + reach * 0.61],
                target=[PARTY[0], LIFT + 0.9, PARTY[1]], fov=38)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--engine", type=Path, required=True, help="pe launcher or engine binary")
    parser.add_argument("--client", type=Path, help="player folder to pair with a bare engine binary")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--settings", type=Path, help="Python file with import_settings(gltf)")
    parser.add_argument("--rig", nargs="+", default=["snow", "fire", "back"],
                        help="snow, fire, back, torch (the whole sweep) or torch0..")
    parser.add_argument("--view", nargs="+", default=["portrait"],
                        help="portrait, profile, crown, nape, cheek, ear, dialogue, play16, play21, play26")
    parser.add_argument("--passes", nargs="+", default=["beauty"],
                        help="beauty, direct, indirect, specular, normals, shadows, albedo, material ...")
    parser.add_argument("--resolution", default="1280x1280")
    parser.add_argument("--tick", type=int, default=90)
    parser.add_argument("--warmup", type=int, default=48)
    parser.add_argument("--height", type=float, default=1.75, help="metres, when a GLB does not state one")
    parser.add_argument("--detail", type=int, help="most materials per character that keep a 1K or 2K map. "
                        "A level holds 64 MiB of them, about six 1K maps, so a party of four needs 1")
    parser.add_argument("--profile", choices=["standard", "compact"])
    parser.add_argument("--export", action="store_true", help="write a web build of the stage under the first rig")
    parser.add_argument("--export-view", nargs="*", default=[],
                        help="with --export: also a build per view whose own camera holds that view, the first "
                             "character's or the party's, for players that draw the game's camera")
    parser.add_argument("--groom", help="grow strands on hair: true or a JSON groom setting such as '{\"strands\":9000}'")
    parser.add_argument("--groom-skip", nargs="*", default=["brow", "lash"],
                        help="hair materials whose names hold one of these words keep cards alone")
    parser.add_argument("--skin-weight", type=float, help="scale of scattering on every skin material, 0 to 1")
    parser.add_argument("characters", nargs="+", help="name=file.glb")
    args = parser.parse_args()
    width, height = (int(v) for v in args.resolution.lower().split("x"))
    rigs = []
    for name in args.rig:
        rigs += [f"torch{i}" for i in range(TORCH_STEPS)] if name == "torch" else [name]
    settings_for = None
    if args.settings:
        spec = importlib.util.spec_from_file_location("stage_settings", args.settings)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        settings_for = module.import_settings

    out = args.out.resolve()
    marker = out / ".character-stage"
    if out.exists() and any(out.iterdir()):
        # Only a folder an earlier run of this script made may be replaced.
        if not marker.is_file():
            parser.error(f"{out} is not empty and was not written by this script")
        shutil.rmtree(out)
    (out / "frames").mkdir(parents=True)
    marker.write_text("Written by tests/character_stage.py. The next run replaces this folder.\n")
    engine = Engine(args.engine, out / "state", args.client)
    project = out / "project"
    version = json.loads(subprocess.check_output([str(engine.binary), "--version"], text=True, env=engine.env))
    revision = engine.call("project.create", path=str(project), template="blank", requestKey="new")["revision"]
    engine.session = engine.call("session.open", project=str(project), requestKey="open")["session"]
    (project / "assets").mkdir(exist_ok=True)

    cast = []
    for index, item in enumerate(args.characters):
        name, _, source = item.partition("=")
        gltf, data = read_gltf(source)
        local = f"assets/{name}.glb"
        shutil.copyfile(source, project / local)
        settings = settings_for(gltf) if settings_for else dict(visual=True, pivot="floor")
        if args.detail is not None:
            # Skin keeps its detail first, then hair, then everything else.
            order = {"skin": 0, "hair": 1}
            large = sorted((k for k, v in settings.get("materials", {}).items() if v.get("textureEdge", 512) > 512),
                           key=lambda k: order.get((settings["materials"][k].get("shading") or {}).get("family"), 2))
            for key in large[args.detail:]:
                del settings["materials"][key]["textureEdge"]
        for key, material in settings.get("materials", {}).items():
            family = (material.get("shading") or {}).get("family")
            if family == "hair" and args.groom and not any(word in key.lower() for word in args.groom_skip):
                material["groom"] = json.loads(args.groom)
            if family == "skin" and args.skin_weight is not None:
                material["shading"]["weight"] = args.skin_weight
        look = gltf.get("asset", {}).get("extras", {}).get("character", {})
        imported = engine.call("asset.import", id=name, path=local, base=revision, requestKey="import-" + name,
                               author="Stage input", license="Local capture only. Not for release.",
                               distribute=True, settings=settings)
        revision = imported["revision"]
        pieces = engine.call("models.inspect", id=name, table="pieces", limit=128)["rows"]
        report = imported["details"]["report"]
        tall = look.get("height", 0) / 100 or report.get("size", [0, args.height, 0])[1] or args.height
        cast.append(dict(name=name, source=str(source), sha256=hashlib.sha256(data).hexdigest(),
                         height=tall, at=[index * SPACING, 0.0], settings=settings,
                         materials=[dict(name=p.get("name"), shading=(p.get("material") or {}).get("shading"),
                                         cutoff=(p.get("material") or {}).get("cutoff")) for p in pieces],
                         triangles=report.get("triangles"), warnings=report.get("warnings"),
                         skinThickness=report.get("skinThickness"), fibreFlow=report.get("fibreFlow"),
                         groom=report.get("groom")))
        print("imported", name, report.get("triangles"), "triangles", flush=True)

    ops = []
    for index, actor in enumerate(cast):
        x, z = actor["at"]
        ops.append(dict(op="create", id=actor["name"], at=[x, LIFT, z],
                        components=dict(Visual=dict(kind="model", asset=actor["name"]))))
        ops.append(dict(op="create", id=actor["name"] + "-ground", at=[x, LIFT - 0.1, z],
                        components=dict(Visual=dict(kind="box", size=[30, 0.2, 30], color="#808284", roughness=0.9))))
    party = cast[:4]
    for index, actor in enumerate(party):
        # A loose diamond, each turned a little differently towards the lens.
        dx, dz = [(-0.9, 0.3), (0.9, 0.2), (-0.35, -1.0), (0.5, -1.2)][index]
        turn = [0.25, -0.3, 0.1, -0.15][index]
        ops.append(dict(op="create", id=actor["name"] + "-party", at=[PARTY[0] + dx, LIFT, PARTY[1] + dz],
                        components=dict(Transform=dict(translation=[PARTY[0] + dx, LIFT, PARTY[1] + dz],
                                                       rotation=[0, math.sin(turn / 2), 0, math.cos(turn / 2)],
                                                       scale=[1, 1, 1]),
                                        Visual=dict(kind="model", asset=actor["name"]))))
    ops.append(dict(op="create", id="party-ground", at=[PARTY[0], LIFT - 0.1, PARTY[1]],
                    components=dict(Visual=dict(kind="box", size=[60, 0.2, 60], color="#808284", roughness=0.9))))
    revision = engine.call("scene.patch", base=revision, ops=ops, requestKey="cast")["revision"]

    frames = []
    lamp_ids = []
    exported = None
    stages = [(a["at"], a["name"]) for a in cast] + [(list(PARTY), "party")]
    for rig_name in rigs:
        rig = RIGS[rig_name]
        ops = [dict(op="remove", entity=i) for i in lamp_ids]
        lamp_ids = []
        ops.append(dict(op="game.set", field="environment", value=dict(vegetation=0, **rig["env"])))
        for at, tag in stages:
            ops.append(dict(op="set", entity=tag + "-ground" if tag != "party" else "party-ground",
                            component="Visual", field="color", value=rig["ground"]))
            tall = next((a["height"] for a in cast if a["name"] == tag), 1.75)
            for n, lamp in enumerate(rig["lamps"]):
                ident = f"{tag}-lamp{n}"
                lamp_ids.append(ident)
                offset = lamp["at"]
                ops.append(dict(op="create", id=ident,
                                at=[at[0] + offset[0], LIFT + offset[1] * tall, at[1] + offset[2]],
                                components=dict(Light={k: lamp[k] for k in ("color", "lumens", "radius", "shadow")})))
        revision = engine.call("scene.patch", base=revision, ops=ops, requestKey=engine.key("rig"))["revision"]
        if args.export and exported is None:
            job = engine.call("build.create", revision=revision, requestKey="stage-build")
            while job.get("state") in {"queued", "running", "interrupted"}:
                job = engine.call("job.wait", job=job["id"], timeoutMs=120000)
            if job.get("state") != "succeeded":
                raise RuntimeError(str(job)[:1800])
            engine.call("export.web", path="dist/web", build=job["build"], requestKey="stage-export")
            exported = dict(build=job["build"], rig=rig_name, path=str(project / "dist/web"), views={})
            print("exported", exported["build"], "under", rig_name, flush=True)
            for view_name in args.export_view:
                # The same stage with the game's own camera on one view.
                held = (play_lens(PLAY[view_name]) if view_name in PLAY
                        else lens(VIEWS[view_name], cast[0]["at"], cast[0]["height"]))
                revision = engine.call("scene.patch", base=revision, requestKey=engine.key("camera"), ops=[
                    dict(op="set", entity="camera", component="Transform", field="translation", value=held["eye"]),
                    dict(op="set", entity="camera", component="Camera", field="target", value=held["target"]),
                    dict(op="set", entity="camera", component="Camera", field="fov", value=held["fov"]),
                ])["revision"]
                job = engine.call("build.create", revision=revision, requestKey="stage-build-" + view_name)
                while job.get("state") in {"queued", "running", "interrupted"}:
                    job = engine.call("job.wait", job=job["id"], timeoutMs=120000)
                if job.get("state") != "succeeded":
                    raise RuntimeError(str(job)[:1800])
                engine.call("export.web", path="dist/web-" + view_name, build=job["build"],
                            requestKey="stage-export-" + view_name)
                exported["views"][view_name] = dict(build=job["build"], path=str(project / ("dist/web-" + view_name)),
                                                    camera=held)
                print("exported", job["build"], "holding", view_name, flush=True)
        for view_name in args.view:
            if view_name in PLAY:
                shots = [("party", play_lens(PLAY[view_name]))]
            else:
                shots = [(a["name"], lens(VIEWS[view_name], a["at"], a["height"])) for a in cast]
            for subject, camera in shots:
                for channel in args.passes:
                    extra = {} if channel == "beauty" else {"pass": channel}
                    if args.profile:
                        extra["profile"] = args.profile
                    started = time.time()
                    shot = engine.call("render.capture", camera=camera, tick=args.tick, resolution=[width, height],
                                       warmup=args.warmup, requestKey=engine.key("frame"), **extra)
                    name = f"{subject}-{rig_name}-{view_name}-{channel}.png"
                    shutil.copyfile(shot["previews"][0], out / "frames" / name)
                    frames.append(dict(file=name, subject=subject, rig=rig_name, view=view_name, channel=channel,
                                       camera=camera, tick=shot.get("tick"), build=shot.get("build"),
                                       seconds=round(time.time() - started, 2)))
                    print(name, frames[-1]["seconds"], "s", flush=True)
    engine.call("render.close")
    record = dict(engine=version, launcher=str(engine.binary), resolution=[width, height], tick=args.tick,
                  warmup=args.warmup, rigs={k: RIGS[k] for k in rigs}, cast=cast, frames=frames,
                  export=exported,
                  # Every lens of the stage, for tools that draw the export themselves.
                  lenses={a["name"]: {k: lens(v, a["at"], a["height"]) for k, v in VIEWS.items()} for a in cast},
                  play={k: play_lens(reach) for k, reach in PLAY.items()})
    (out / "stage.json").write_text(json.dumps(record, indent=1) + "\n")
    print("wrote", out / "stage.json")


if __name__ == "__main__":
    main()
