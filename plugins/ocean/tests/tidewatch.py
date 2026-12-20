"""Rebuild Tidewatch from blank projects. Use the pinned public SDK only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

PACKAGE = Path(__file__).resolve().parents[1]
SOURCE = PACKAGE / "examples/tidewatch"
REVIEWED = {
    "body.actuate", "body.read", "body.mesh", "channel.write", "components.read", "components.write",
    "method.read", "method.write", "terrain.sample", "time.tick", "transform.read",
    "weather.sample", "world.seed", "gpu.frame", "gpu.storage", "gpu.compute",
    "gpu.render", "gpu.channels", "gpu.terrain", "gpu.particles", "gpu.scene",
    "water.surface", "water.render"
}
CONTROL = {
    "tidewatch.psy": "086db98fa2c6b6c35312c98f582cf89cf909473cf8f54296e491b01631c0eb79",
    "tidewatch.game.psy": "f8ae3a65e508097d025b300a276c3fc60844df49f804ab11836f98f816bdb73d",
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_text())


def write(path, content):
    path.write_text(json.dumps(content, indent=2, allow_nan=False) + "\n")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def path_commands(cameras):
    commands = []
    for shot in cameras["shots"][1:]:
        for delta, actions in [(0, {"view": 1}), (2, {})]:
            tick = shot["start"] + delta
            commands.append({"id": "v" + str(tick), "tick": tick,
                             "action": "input", "input": actions})
    return commands


def native(client, receipt, trial):
    """Replay clip.mjs's separate input path, in addition to the authored crossing route."""
    run = client("run.start", build=receipt["build"], requestKey="clip/start")["run"]
    for command in trial["commands"]:
        client("run.input", run=run, command=command, expectedTick=0,
               requestKey="clip/" + command["id"])
    before, checks = 0, []
    for index, shot in enumerate(trial["cameras"]["shots"]):
        tick = shot["end"]
        row = client("run.step", run=run, ticks=tick - before, expectedTick=before,
                     requestKey="clip/step/" + str(tick))
        state = client("play.inspect", run=run)["state"]
        require(row["tick"] == tick and state["view"] == index and not state["fixed"],
                f"Unexpected committed view at {tick}: {state}")
        checks.append({"tick": tick, "digest": row["digest"], "state": state})
        before = tick
    client("run.stop", run=run, expectedTick=before, requestKey="clip/stop")
    return checks


def scene_hashes(world, variant):
    """Use cooked scene data. Driver/extension bindings may differ on the packet."""
    game, entities = world["game"], world["scene"]["entities"]
    by_id = {e["id"]: e for e in entities}
    packet = by_id["packet"]["components"]
    geometry = {k: packet[k] for k in ("Transform", "Visual")}
    parts = [e for e in entities if e.get("parent") == "packet"]
    require(len(parts) == 15 and sum("Light" in p["components"] for p in parts) == 4,
            "Expected eleven compound packet meshes and four lamps")
    terrain = dict(game["terrain"])
    hydrology = terrain.pop("hydrology", None)
    plugins = game["play"].get("plugins", {})
    if variant == "control":
        require(not plugins and len(hydrology["bodies"][0]["waves"]) == 4,
                "Control must be the original four-wave water with zero plugins")
        require(sum("Emitter" in e["components"] for e in entities) == 10,
                "Control lost one of the waterline emitters")
    else:
        require(list(plugins) == ["ocean"] and not hydrology and terrain["water"] == "dry",
                "Ocean must be the only water provider")
        require(not any("Emitter" in e["components"] or e["id"].startswith("wake") for e in entities),
                "Ocean inherited a control emitter or wake")
    inputs = {"packet": [geometry, parts], "environment": game["environment"],
              "terrain": terrain, "camera": by_id["camera"], "seed": game["seed"]}
    return {k: digest(json.dumps(v, sort_keys=True, separators=(",", ":")).encode())
            for k, v in inputs.items()}


def ocean_author():
    source = (SOURCE / "tidewatch.psy").read_text()
    header = source[:source.index('ops.push({op:"water.configure"')]
    header = header.replace("{state:{view:0,fixed:false,bow:0}", "{sdk:{version:1},state:{view:0,fixed:false,bow:0,aft:0}")
    header = header.replace('label:"Fixed spray"', 'label:"Hull spray"')
    header = header.replace("switches between live and fixed spray height", "toggles hull spray")
    packet = source[source.index("const oak="):source.index("for(let i=0;i<8;i++)")]
    crossing = source[source.index('route("crossing"'):source.index("return await assemble()")]
    return header + packet + crossing + (SOURCE / "ocean-install.psy").read_text()


def prepare_ocean(client, folder):
    """Register only the local package within the fresh test service root."""
    manifest = read(PACKAGE / "plugin.json")
    require(manifest["id"] == "ocean" and not manifest.get("dependencies"),
            "Tidewatch requires the independent local Ocean package")
    require(set(manifest["permissions"]) <= REVIEWED, "Review changes to Ocean permissions")
    client("registry.add", id="tidewatch", source=str(PACKAGE), requestKey="registry")
    release = client("plugin.package.inspect", id="ocean", registry="tidewatch")["release"]
    pin = {"registry": "tidewatch", "id": "ocean", "version": manifest["version"],
           "sha256": release["sha256"], "allow": {"ocean": manifest["permissions"]}}
    program = folder / "ocean.psy"
    program.write_text(ocean_author())
    program.with_suffix(".game.psy").write_bytes((SOURCE / "ocean.game.psy").read_bytes())
    write(program.with_suffix(".data.json"), pin)
    return program


def playable(home, folder, cameras, variant):
    # Actual menu and keyboard input, independent of the fixed-rate capture.
    sequence = [[25, [], "bow"], [70, ["Space"]], [90, []],
                [110, [], "waterline"], [155, ["KeyF"]], [175, []],
                [195, [], "toggle"], [240, ["Space"]], [260, []], [285, [], "stern"]]
    play = folder / "play"
    env = dict(os.environ, REPORT=str(folder), FRAMES=str(play), GAME="",
               W="1152", H="648", SHORT="1", INPUTS=json.dumps(sequence))
    subprocess.run(["node", home / "tests/plugins/playable.mjs"], env=env, check=True)
    observations = {}
    for i, name in enumerate(("bow", "waterline", "toggle", "stern")):
        row = read(play / (name + ".json"))
        actual = row["camera"]["eye"]
        expected = cameras["shots"][[0, 1, 1, 2][i]]["anchor"][0]
        title = row["hud"]["play"]["title"]
        toggle = "Fixed height" if variant == "control" else "Hull spray off"
        require(len(actual) == 3 and max(abs(a-b) for a, b in zip(actual, expected)) < 1e-5
                and title == ("Live waterline" if i < 2 else toggle)
                and row["ui"]["backend"] == "wgpu" and row["phase"] == "playing",
                f"Standalone {variant} input failed at {name}")
        observations[name] = {"tick": row["tick"], "eye": actual, "title": title}
    return observations


def build(home, engine, out, trial, variant, browser):
    from author import Client
    folder = out / variant
    folder.mkdir()
    client = Client(engine, folder / "state")
    program = SOURCE / "tidewatch.psy"
    if variant == "ocean":
        program = prepare_ocean(client, folder)
    cmd = [sys.executable, "-B", home / "scripts/author.py", program,
           "--engine", engine, "--id", "tidewatch", "--out", folder]
    if browser:
        cmd.append("--browser")
    subprocess.run(cmd, check=True)
    receipt = read(folder / "author.json")
    require(receipt["complete"] and receipt["routes"] and
            all(r["verdict"] == "pass" for r in receipt["routes"]), "Route incomplete")
    client.session = receipt["session"]
    app = Path(receipt["export"]) / ("app-" + receipt["build"])
    verified = json.loads(subprocess.check_output([engine, "verify", receipt["export"]],
                          env=client.env))
    require(verified == receipt["verification"], "Export verification changed")
    world = read(app / "world.json")
    record = {
        "build": receipt["build"], "runtime": receipt["runtime"],
        "verification": verified, "routes": receipt["routes"],
        "scene": scene_hashes(world, variant),
        "native": native(client, receipt, trial)
    }
    if browser:
        record["playable"] = playable(home, folder, trial["cameras"], variant)
    trial["variants"][variant] = record
    if variant == "ocean":
        record["phaseSelection"] = read(SOURCE / "phase.json")
        record["package"] = pin = read(folder / "ocean.data.json")
        lock = world["game"]["packageLock"]["ocean"]
        require(lock["sha256"] == pin["sha256"] and lock["version"] == pin["version"] and
                sorted(lock["permissions"]) == sorted(pin["allow"]["ocean"]),
                "Exported package does not match the approved local release")
        record["guestDigest"] = world["game"]["play"]["plugins"]["ocean"]["digest"]
        control = trial["variants"]["control"]
        require(record["scene"] == control["scene"], "Packet, lighting, terrain, seed or camera changed")
        for k in ("cliSha256", "moduleSha256", "bootSha256"):
            require(record["runtime"][k] == control["runtime"][k], "Mismatched engine " + k)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="A new output directory")
    parser.add_argument("--control-only", action="store_true", help="No package, SDK control only")
    parser.add_argument("--browser", action="store_true", help="Run browser routes and capture sequences")
    parser.add_argument("--profile", choices=["standard", "compact", "both"], default="both")
    parser.add_argument("--stride", type=int, default=1,
                        help="Save one image per N frames. Still simulate and draw every frame.")
    args = parser.parse_args()
    require(1 <= args.stride <= 16, "Choose a screenshot stride between 1 and 16")
    home = Path(os.environ["ENGINE_HOME"]).resolve()
    engine = Path(os.environ.get("ENGINE", home / "engine")).resolve()
    sys.path.insert(0, str(home / "scripts"))
    out = args.out.resolve()
    out.mkdir(parents=True)
    os.environ["ENGINE_STATE"] = str(out / "state")
    for name, sha in CONTROL.items():
        require(digest((SOURCE / name).read_bytes()) == sha, "Modified control " + name)
    cameras = read(SOURCE / "cameras.json")
    trial = {"cameras": cameras, "commands": path_commands(cameras), "source": CONTROL,
             "engine": json.loads(subprocess.check_output([engine, "--version"])), "variants": {}}
    build(home, engine, out, trial, "control", args.browser)
    if not args.control_only:
        build(home, engine, out, trial, "ocean", args.browser)
    write(out / "trial.json", trial)
    subprocess.run(["node", Path(__file__).with_name("tidewatch-route.mjs"), out], check=True)
    if args.browser:
        subprocess.run(["node", Path(__file__).with_suffix(".mjs"), out,
                        args.profile, str(args.stride)], check=True)


if __name__ == "__main__":
    main()
