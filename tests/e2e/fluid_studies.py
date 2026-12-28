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
# Captured from the Rust reference release, including the complete ordered scene
# and fluid plan. No renderer, system clock, project revision or path is hashed.
EXPECTED = {
    "blaze": (975, "091c721948eba2ded7ead4ff86ebea2c37f1d10afd2d32ebc89bf5a7a45ffbd3"),
    "burst": (103, "290ebecf378237f7ad1ef2e84dd3472cc8d166f7510b238332f3c4d45a48669f"),
    "campfire": (369, "dad0b86e127e81e4e4348d1178638e36aa34182125a2d486b2667d26e38b2e7a"),
    "fire": (292, "2920dc8113054a6bbc5ec632be085a62ae13202c2bd3787d31b1230065500482"),
    "flood": (249, "206bc08a919c44f9bf8689584f2be36140e070a77287a4e7933066a647dfa685"),
    "fountain": (681, "ccae4db06f5d0c8148335b9481136c42bc007dc9c0521759466d828083666a30"),
    "mud": (246, "f2157c44914ce13423f55dcfb6bc066b53baa12c220f238b763ec9d51d768db9"),
    "volcano": (281, "672ff215faa305e4e741884d845ada3dc75916d45f33df6b56230b5976d8c7e9"),
    "vortex": (402, "c60112a47b14e51f3767430cd9da103046eec5bfdb2c6d15fa2f388ae6521c94"),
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
