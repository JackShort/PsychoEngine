"""Compare Bell Yard CLI routes and exported Wasm at every tick.

Run after building both engines and web players. Supply --rust-home,
--rust-engine and a fresh --out directory for the isolated projects.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess

from linked_menu import ROOT, Client, await_build


def export(home, engine, base, variant):
    project = base / variant
    shutil.copytree(home / "tests/fixtures/bell-yard", project,
                    ignore=shutil.ignore_patterns(".engine", "dist"))
    settings = project / "game.json"
    game = json.loads(settings.read_text())
    if not game["play"]["sdk"]:
        raise ValueError(f"Expected a scripted game in {settings}")
    if variant == "bare":
        del game["play"]["sdk"]
        settings.write_text(json.dumps(game))
    client = Client(engine.resolve(), base / ("state-" + variant))
    client.env.update(ENGINE_HOME=str(home.resolve()), ENGINE_RESIDENT="0")
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    for route in ("miss", "ring"):
        result = client("route.play", route=route, requestKey=route)
        (base / f"{variant}-{route}.json").write_text(json.dumps(result))
        if result["verdict"] != "pass":
            raise RuntimeError(result)
    job = await_build(client, client("build.create", revision=opened["revision"],
                                     requestKey="build"), timeout=1600)
    if job["state"] != "succeeded":
        raise RuntimeError(job)
    client("export.web", build=job["build"], path="dist/web", requestKey="web")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust-home", type=Path, required=True)
    parser.add_argument("--rust-engine", type=Path, required=True)
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    rust, venom = (args.out.resolve() / name for name in ("rust", "venom"))
    for variant in ("sdk", "bare"):
        export(args.rust_home, args.rust_engine, rust, variant)
        export(ROOT, args.engine, venom, variant)
        subprocess.run(["node", Path(__file__).with_name("bell-parity.mjs"),
                        rust, venom, variant], check=True, timeout=180)


if __name__ == "__main__":
    main()
