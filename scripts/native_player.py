#!/usr/bin/env python3
"""Build the desktop player that export.native packs beside a game.

Without --target the player is for this machine and goes in target/native.
A Mac can also build the Windows player, which goes in target/native/windows-x64.
Each player has its notices and a receipt beside it. The engine checks the
receipt before it packs the player. Stdout is one JSON record.

For this machine it also builds the authoring player in target/native/authoring.
That one holds the path tracer and the authoring tools, draws the engine's
previews and never ships.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
import release_env
import shader_compiler

ROOT = Path(__file__).resolve().parents[1]
NAME = "psychoengine-player"
RECEIPT = NAME + ".json"
NOTICES = "NATIVE-THIRD-PARTY-NOTICES.txt"
# What only the authoring player has: features of crates/desktop.
AUTHORING = ("path-tracer", "fluid-studio")
# What the player is compiled from. The engine warns when these files have
# changed since the player was built. Keep in step with crates/engine/src/desktop.rs.
SOURCES = ("Cargo.lock", "crates/art", "crates/desktop", "crates/interface", "crates/render", "crates/world", "plugins")
# Players another machine can build, by host: target name to Rust triple.
CROSS = {"macos": {"windows-x64": "x86_64-pc-windows-gnu"}}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def host():
    system = {"darwin": "macos", "win32": "windows", "linux": "linux"}.get(sys.platform)
    machine = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}.get(platform.machine().lower())
    require(system and machine, "No desktop player for " + sys.platform + " on " + platform.machine())
    return system + "-" + machine


def folder(target):
    return ROOT / "target/native" / ("" if target == host() else target)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def source_digest(root=ROOT):
    """SHA-256 over the path and digest of each file the player is compiled from."""
    names = []
    for entry in SOURCES:
        path = root / entry
        if path.is_file():
            names.append(entry)
        for at, dirs, files in os.walk(path):
            # Tests are not compiled into the player. Dot files are not source.
            dirs[:] = [d for d in dirs if not d.startswith(".") and d not in ("tests", "target")]
            names += [(Path(at) / f).relative_to(root).as_posix() for f in files if not f.startswith(".")]
    state = hashlib.sha256()
    for name in sorted(names, key=str.encode):
        state.update((name + "\0" + sha((root / name).read_bytes()) + "\n").encode())
    return state.hexdigest()


def version():
    stamped = os.environ.get("PSYCHOENGINE_BUILD_VERSION", "").strip()
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8").split("[workspace.package]", 1)[1]
    return stamped or re.search(r'^version = "([^"]+)"$', text, re.M)[1]


def receipt(target, triple, player, notices, source):
    return {"schema": 1, "target": target, "triple": triple, "version": version(),
            "bytes": len(player), "sha256": sha(player), "noticesSha256": sha(notices), "sourceSha256": source}


def fetch():
    """Every locked crate, for all targets. Offline when the cache has them."""
    command = ["cargo", "fetch", "--locked"]
    if subprocess.run([*command, "--offline"], cwd=ROOT, capture_output=True).returncode:
        print("Fetching the locked crates from crates.io", file=sys.stderr)
        subprocess.run(command, cwd=ROOT, check=True, stdout=sys.stderr)


def cross(target, binary, jobs):
    require(shutil.which("zig"), "Zig links the " + target + " player and is not installed. Run: brew install zig")
    fetch()
    # --bootstrap fetches the Rust standard library for the target, once, from
    # static.rust-lang.org at the digest in this toolchain's own manifest.
    subprocess.run([sys.executable, "-B", str(ROOT / "scripts/cross_build.py"), "--package", "desktop", "--target", target,
                    "--output", str(binary), "--jobs", str(jobs), "--bootstrap", "--replace"],
                   cwd=ROOT, check=True, stdout=sys.stderr)


def native(binary, jobs, features=()):
    mac = sys.platform == "darwin"
    command = ["cargo", "rustc" if mac else "build", "--locked", "--release", "-p", "desktop",
               *(["--features", ",".join(features)] if features else []), *(["--jobs", str(jobs)] if jobs else [])]
    # The names of functions stay in a copy, and the player goes without.
    command += ["--bin", binary.name, "--", "-Cstrip=none"] if mac else []
    # Windows does not come with vcruntime140.dll. A player that asks for it
    # starts only where another program installed it, so it goes inside.
    extra = ("-Ctarget-feature=+crt-static",) if os.name == "nt" else ()
    subprocess.run(command, cwd=ROOT, check=True, stdout=sys.stderr, env=release_env.for_cargo(os.environ, extra=extra))
    built = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target") / "release" / binary.name
    if built.suffix == ".exe":
        release_env.windows_stack(built)
    # A running player keeps its file. The new one takes the name.
    if os.name == "nt":
        shader_compiler.make_way(binary)
    fresh = binary.with_name(binary.name + ".new")
    shutil.copy2(built, fresh)
    if mac:
        # It keeps the file's ID and signs again, under this file's passing name.
        subprocess.run(["strip", str(fresh)], check=True, stdout=sys.stderr)
        subprocess.run(["codesign", "--force", "--sign", "-", "--identifier", binary.name, str(fresh)], check=True, stdout=sys.stderr)
        shutil.copy2(built, binary.with_name(binary.name + ".symbols"))
    os.replace(fresh, binary)
    # What scripts/crash_symbols.py and debuggers need to read a crash report.
    symbols = built.with_name(built.stem.replace("-", "_") + ".pdb")
    if symbols.is_file():
        shutil.copy2(symbols, binary.with_name(symbols.name))


def build(target, jobs, authoring=True):
    here = host()
    choices = CROSS.get(here.split("-")[0], {})
    require(target == here or target in choices,
            f"A {here} machine builds the player for " + " and ".join([here, *choices]) +
            f". For {target}, run scripts/native.sh on such a machine and copy its target/native folder to target/native/{target} here")
    out = folder(target)
    out.mkdir(parents=True, exist_ok=True)
    binary = out / (NAME + (".exe" if target.startswith("windows-") else ""))
    # Without its receipt a player is not packed, so a build that stops half
    # way cannot leave a player that passes for the new one.
    (out / RECEIPT).unlink(missing_ok=True)
    source = source_digest()
    if target == here:
        native(binary, jobs)
        triple = re.search(r"^host: (.+)$", subprocess.check_output(["rustc", "-vV"], text=True), re.M)[1]
    else:
        cross(target, binary, jobs or 2)
        triple = choices[target]
    release_env.for_game(binary)
    subprocess.run([sys.executable, "-B", str(ROOT / "scripts/native_notices.py"), "--target", triple, "--output", str(out / NOTICES)],
                   cwd=ROOT, check=True, stdout=sys.stderr)
    if target.startswith("windows-"):
        # Direct3D 12 compiles its shaders with Microsoft's DXC, when it has it.
        subprocess.run([sys.executable, "-B", str(ROOT / "scripts/shader_compiler.py"), "--output", str(out), "--arch", target.split("-")[1],
                        "--notices", str(out / NOTICES)], cwd=ROOT, check=True, stdout=sys.stderr)
    require(source_digest() == source, "The player's source changed during the build. Run it again")
    record = receipt(target, triple, binary.read_bytes(), (out / NOTICES).read_bytes(), source)
    (out / RECEIPT).write_bytes((json.dumps(record, indent=2) + "\n").encode())
    if target != here or not authoring:
        return dict(record, player=str(binary))
    own = out / "authoring"
    own.mkdir(exist_ok=True)
    native(own / binary.name, jobs, AUTHORING)
    # Windows looks for the shader compiler beside the program.
    for library in out.glob("*.dll"):
        if os.name == "nt":
            shader_compiler.make_way(own / library.name)
        shutil.copy2(library, own / library.name)
    return dict(record, player=str(binary), authoring=str(own / binary.name))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", default="native", help="native (default), or windows-x64 on a Mac")
    parser.add_argument("--jobs", type=int, help="Parallel compile jobs. Defaults to all cores, or 2 for another platform")
    parser.add_argument("--game-only", action="store_true", help="Leave out the authoring player. Path-traced pictures and films need it")
    args = parser.parse_args()
    print(json.dumps(build(host() if args.target == "native" else args.target, args.jobs, not args.game_only)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit("Player build failed: " + str(error))
