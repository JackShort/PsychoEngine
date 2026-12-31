#!/usr/bin/env python3
"""Build and run a trusted, offline Venom authoring package beside a linked game.

    scripts/with-env python3 -B scripts/author_tool.py PROJECT TOOL_DIR [-- ARGS...]

TOOL_DIR contains package.blood (with an entry) and src/. It may depend on engine
packages, authoring plugins and the project's pure packages. Only the caller names
the executable package. It runs in the caller's directory with its environment.
Use --build-only before PROJECT to print the resulting executable path instead.
"""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys

sys.dont_write_bytecode = True
import link_game
import player_sources
import release_env

ROOT = Path(__file__).resolve().parents[1]
TOOL = Path("targets/author-tool")


def engine_sources(generated):
    # Read the current generated manifests directly. The last workspace may
    # have a different dependency set, even when the tool did not change.
    local = {}
    for relative, data in generated.items():
        if relative.name == "package.blood":
            name, deps = player_sources.manifest(relative, data.decode("utf-8"))
            if name in local:
                raise ValueError(f"Duplicate authoring package '{name}' at {relative}")
            local[name] = deps
    engine = player_sources.packages(ROOT)
    for name in local.keys() & engine.keys():
        raise ValueError(f"An engine package is already named '{name}'")
    pending = [dep for deps in local.values() for dep in deps]
    seen = set(local)
    entries = []
    while pending:
        name = pending.pop()
        if name in seen:
            continue
        if name not in engine:
            raise ValueError(f"Unknown dependency '{name}' in the authoring workspace")
        seen.add(name)
        source, deps = engine[name]
        relative = source.relative_to(ROOT)
        if relative / "package.blood" in generated:
            raise ValueError(f"An engine package already occupies '{relative}'")
        entries.append(relative)
        pending.extend(deps)
    return entries


def stage_sources(game, tool, slot):
    # Project and external tool inputs are byte-compared overlays. Engine
    # packages use the same incremental copy and pruning as the native player.
    generated = {Path("packages") / name: data for name, data in game.files.items()}
    generated[Path("workspace.blood")] = (ROOT / "workspace.blood").read_bytes()
    generated[TOOL / "package.blood"] = (tool / "package.blood").read_bytes()
    links = {}

    def collect(directory):
        for path in directory.iterdir():
            relative = TOOL / path.relative_to(tool)
            if path.is_symlink():
                links[relative] = (os.readlink(path), path.is_dir())
            elif path.is_dir():
                collect(path)
            else:
                generated[relative] = path.read_bytes()

    # Preserve the old copytree(symlinks=True) semantics for external sources.
    def install_links(stage):
        for relative, (target, is_dir) in links.items():
            path = stage / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.symlink_to(target, target_is_directory=is_dir)

    collect(tool / "src")
    return link_game.lasting_sync(ROOT, game, slot, engine_sources(generated), generated=generated,
                                  ignore_dirs=("target", ".git", ".cache"), after_sync=install_links)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("project", type=Path)
    parser.add_argument("tool", type=Path)
    parser.add_argument("args", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    game = link_game.Link(args.project)
    if game.game in (".", ".."):
        parser.error("Invalid game directory name")
    tool = args.tool.resolve(strict=True)
    env = release_env.tool_environment(os.environ)
    # An explicit checkout database can silently build a different workspace.
    # Keep the physical checkout, cache slot and unmodified product stable.
    env.pop("VENOM_DB", None)
    env.pop("BLOOD_DB", None)
    slot = "author-" + hashlib.sha256(os.fsencode(tool)).hexdigest()[:16]
    with stage_sources(game, tool, slot) as stage:
        binary = stage / "target" / ("author.exe" if os.name == "nt" else "author")
        binary.parent.mkdir(exist_ok=True)
        # Always ask Venom to validate its inputs, including its compiler and std store.
        subprocess.run([env["VENOM_BIN"], "build", "--opt", "2", "--fp-strict", "--lto", "off",
                        "-o", str(binary), *release_env.venom_store_args(env, slot=slot)],
                       cwd=stage / TOOL, env=env, check=True, stdout=sys.stderr)
        if args.build_only:
            print(binary)
            return 0
        return subprocess.run([str(binary), *args.args]).returncode


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
    except (OSError, ValueError) as error:
        sys.exit(str(error))
