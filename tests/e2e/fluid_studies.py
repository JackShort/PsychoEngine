"""Author all nine fluid studies and run their typed gameplay through the CLI and desktop."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, program_inputs, root, with_libraries  # noqa: E402

STUDY = root / "plugins/fluids/examples/study.venom"
# The number of parts, and a hash of the whole scene in its order and of the fluid plan.
# No renderer, system clock, project revision or path is hashed.
EXPECTED = {
    "blaze": (975, "9f0335a212794d229a005c066af5389e90b5c21c0fb4807dd24a87d4cbb35839"),
    "burst": (103, "0df2176bb1b2eea3ba2e8aa4e4465b9d11bf9f4fbf91fedaad5ccbbb74b60457"),
    "campfire": (369, "52d37a39c409eb7655ed644c59ed34400d98b71d6841c6aecbf1724f79084c15"),
    "fire": (292, "ec2a6b79537e4ea08d0dd521759389cc5e6b59d9c8b71eeb784b92ca6eb95ffd"),
    "flood": (249, "f6eef6cc6e3395cea38a5ef48984b79f7e83518f02bf9034ae996b06b7d74041"),
    "fountain": (681, "fe84b1e2993ae6af0082d653338bdb46f2eaa89b8265b23aa2e017d5bfaf260c"),
    "mud": (246, "55678fee0601d3ef6ab436c7cae7f370f887f95244a81af18d578721ff7cd92b"),
    "volcano": (281, "247bae3ee50c475770f343c99923cf1f45173c3561fc28c45a289a9a570358d0"),
    "vortex": (402, "1f6832eaccded35dfadb86fa5eb3e1b17608b4877d72863fd3b84bbf4292cbdd"),
}

BODY_DEFAULTS = dict(enabled=True, sensor=False, layer=1, mask=4294967295, mass=1,
                     friction=.6, restitution=0, gravityScale=1, linearDamping=0,
                     angularDamping=0, velocity=[0, 0, 0], angularVelocity=[0, 0, 0],
                     lockRotation=False, ccd=False, canSleep=True, buoyancy=0)


def canonical(value):
    # Rust elides default rotations and side counts. Both draw paths use
    # single precision geometry. Preserve every other key and list order.
    if isinstance(value, dict):
        fields = {}
        for key, item in value.items():
            if key == "segments" and item == 24:
                continue
            if key == "rotation" and item == [0, 0, 0, 1]:
                continue
            if (key == "size" and item == [1, 1, 1]) or (key == "emission" and item == 0):
                continue
            if key == "Body":
                item = {**BODY_DEFAULTS, **item}
            if key == "Driver":
                item = {"hidden": False, "data": None, "receive": None, **item}
            fields[key] = canonical(item)
        return fields
    if isinstance(value, list):
        return [canonical(x) for x in value]
    if type(value) in (float, int) and abs(value) < 1 << 24:
        return struct.unpack("<f", struct.pack("<f", value or 0))[0]
    return value


def fingerprint(project):
    game = json.loads((project / "game.json").read_text())
    scene = json.loads((project / "scenes/main.scene.json").read_text())
    plan = game["play"]["state"]["plan"]
    assert plan["ok"] and not plan["issues"], plan
    parts = sum(len(e["components"].get("Visual", {}).get("parts", [])) for e in scene["entities"])
    snapshot = canonical([scene["entities"], plan])
    blob = json.dumps(snapshot, sort_keys=True, allow_nan=False, separators=(",", ":")).encode()
    return parts, hashlib.sha256(blob).hexdigest()


def check(engine, player, out, name):
    project = out / ("project-" + name)
    c = Client(engine, out / ("state-" + name))
    c("project.create", template="blank", id=name, path=str(project), requestKey="project")
    c.session = c("session.open", project=str(project), branch="main", requestKey="open")["session"]
    try:
        params = program_inputs(STUDY)
        params["data"] = {"name": name}
        made = c("script.run", source=with_libraries(STUDY), input=params, requestKey="assemble")
        c("workspace.sync", base=made["result"]["revision"], requestKey="sync")
    finally:
        c("session.close", requestKey="close")

    actual = fingerprint(project)
    assert actual == EXPECTED[name], (name, actual, EXPECTED[name])
    cli = json.loads(subprocess.check_output(
        [engine, "dev.route", project, "--route", "opening"], timeout=300))
    assert cli["verdict"] == "pass" and cli["status"]["tick"] == 240, cli
    assert cli["status"]["receipts"] == 3, cli
    report = out / (name + ".json")
    subprocess.run([player, project, "--route", project / "routes/opening.json",
                    "--report", report], check=True, timeout=300)
    desktop = json.loads(report.read_text())
    assert desktop["verdict"] == "pass" and desktop["restored"], desktop
    assert desktop["checkpoints"] and all(row["match"] for row in desktop["checkpoints"]), desktop
    assert all(row["accepted"] for row in desktop["receipts"]), desktop
    assert desktop["status"] == cli["status"], (name, desktop["status"], cli["status"])
    print(name, actual[0], "parts, 240 ticks,", desktop["digest"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    parser.add_argument("player", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="fluid-studies-") as temp:
        out = (args.out or Path(temp)).resolve()
        out.mkdir(exist_ok=True, parents=True)
        for name in EXPECTED:
            check(args.engine.resolve(), args.player.resolve(), out, name)


if __name__ == "__main__":
    main()
