#!/usr/bin/env python3
"""Cross-build Venom CLI (`pe`), desktop player (`player-desktop`), or web player (`player-web`).

Locked shipping platform matrix (macOS Intel x86_64 and Linux musl retired):
  - macos-arm64  -> aarch64-apple-darwin
  - linux-x64    -> x86_64-unknown-linux-gnu   (glibc)
  - linux-arm64  -> aarch64-unknown-linux-gnu  (glibc)
  - windows-x64  -> x86_64-pc-windows-gnu
  - wasm32       -> wasm32-unknown-unknown

Native builds use the wgpu graphics and shader compiler library. Only the plan is written to stdout.
"""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
import disk_room
import player_sources
import release_env

ROOT = Path(__file__).resolve().parents[1]
LAB = ROOT / "target" / "cross-lab"

# Locked shipping platform matrix: target label -> (Venom/LLVM triple, optional Zig linker triple).
TARGETS = {
    "macos-arm64": ("aarch64-apple-darwin", None),
    "linux-x64": ("x86_64-unknown-linux-gnu", "x86_64-linux-gnu"),
    "linux-arm64": ("aarch64-unknown-linux-gnu", "aarch64-linux-gnu"),
    "windows-x64": ("x86_64-pc-windows-gnu", "x86_64-windows-gnu"),
    "wasm32": ("wasm32-unknown-unknown", None),
}

# Logical --package -> (Venom build entry, executable basename, workspace package dir).
PACKAGES = {
    "engine": ("pe.main", "engine", "targets/pe"),
    "desktop": ("pe_player_desktop.main", "psychoengine-player", "targets/player-desktop"),
    "web": ("player-web", "player_bg.wasm", "targets/player-web"),
}

# Which marks each of them carries: a player its own, the engine those of both players.
MARKS = {
    "engine": (player_sources.PLAYER, player_sources.WEB_PLAYER),
    "desktop": (player_sources.PLAYER,),
    "web": (player_sources.WEB_PLAYER,),
}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def sha(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def host_target():
    system = {"darwin": "macos", "win32": "windows", "linux": "linux"}.get(sys.platform)
    machine = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}.get(
        platform.machine().lower()
    )
    key = f"{system}-{machine}" if system and machine else "unknown"
    return key


def read(cmd, env=None):
    return subprocess.check_output(cmd, cwd=ROOT, text=True, env=env).strip()


def binary_info(path, name):
    """Validate executable header matches the locked platform matrix target."""
    expected, _ = TARGETS[name]
    with Path(path).open("rb") as f:
        data = f.read(128)
        if name == "wasm32":
            require(len(data) >= 8 and data[:8] == b"\x00asm\x01\x00\x00\x00",
                    "Expected a WebAssembly 1.0 module for " + expected)
            return "Wasm32"
        require(len(data) >= 64, "Truncated executable")
        if name == "macos-arm64":
            magic, cpu, _, kind = struct.unpack_from("<IIII", data)
            require(
                magic == 0xfeedfacf and kind == 2 and cpu == 0x0100000c,
                "Expected a 64-bit ARM64 Mach-O executable for " + expected,
            )
            return "Mach-O-arm64"
        if name == "windows-x64":
            require(data[:2] == b"MZ", "Missing Windows executable header")
            f.seek(struct.unpack_from("<I", data, 60)[0])
            pe = f.read(26)
            require(
                len(pe) == 26
                and pe[:6] == b"PE\x00\x00\x64\x86"
                and pe[24:] == b"\x0b\x02"
                and struct.unpack_from("<H", pe, 22)[0] & 0x2002 == 2,
                "Expected an x64 PE32+ executable",
            )
            release_env.windows_stack(path)
            return "PE32+"
        if name in ("linux-x64", "linux-arm64"):
            expected_mach = 62 if name == "linux-x64" else 183
            require(
                data[:6] == b"\x7fELF\x02\x01"
                and struct.unpack_from("<HH", data, 16) in ((2, expected_mach), (3, expected_mach)),
                f"Expected a 64-bit ELF executable for {expected}",
            )
            return f"ELF64-glibc-{'x64' if name == 'linux-x64' else 'arm64'}"
        raise ValueError("Unsupported target: " + name)


@contextmanager
def exclusive(lab):
    lab.mkdir(parents=True, exist_ok=True)
    if os.name == "nt":
        yield
        return
    import fcntl

    with (lab / ".build.lock").open("a+") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as e:
            raise ValueError("A cross-build is already using this lab") from e
        yield


def resolve_venom_bin(venom):
    if os.name == "nt" and not Path(venom).is_file() and Path(venom + ".exe").is_file():
        return venom + ".exe"
    return venom


def posix_sh():
    found = shutil.which("sh")
    if found:
        return found
    if os.name == "nt":
        for candidate in (
            r"C:\Program Files\Git\bin\sh.exe",
            r"C:\Program Files\Git\usr\bin\sh.exe",
        ):
            if Path(candidate).is_file():
                return candidate
    return "sh"


def plan(args):
    triple, zig_arch = TARGETS[args.target]
    env = release_env.tool_environment(os.environ)
    venom = resolve_venom_bin(env["VENOM_BIN"])
    store = env["BLOOD_STD_STORE"]
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    require(Path(store).is_dir(), f"Venom std-store not found at BLOOD_STD_STORE={store}")

    package_key = "web" if args.target == "wasm32" else args.package
    entry, bin_name, pkg_dir = PACKAGES[package_key]
    if args.target == "windows-x64" and not bin_name.endswith(".exe"):
        bin_name += ".exe"

    host = host_target()
    if args.target == "windows-x64" and host == "windows-x64":
        triple = "x86_64-pc-windows-msvc"
    tools = {
        "venom": read([venom, "--version"], env=env),
        "venomBin": venom,
        "stdStore": store,
    }
    if args.target == "wasm32":
        wasm_ld = shutil.which("wasm-ld", path=env["PATH"])
        require(wasm_ld, "wasm-ld is required on PATH for wasm32 builds (brew install lld@22)")
        tools["wasmLd"] = wasm_ld
    elif args.target != host and zig_arch:
        zig = shutil.which("zig", path=env["PATH"])
        if zig:
            tools["zig"] = read([zig, "version"], env=env)
            tools["zigTarget"] = zig_arch

    artifact = LAB / "out" / args.target / bin_name
    output = args.output.absolute()

    if args.check:
        store_args = release_env.venom_store_args(env, slot="test")
        command = [venom, "check", "--all-errors", *store_args, pkg_dir]
    elif args.target == "wasm32":
        command = [posix_sh(), str(ROOT / "scripts/wasm.sh"), "web"]
        artifact = ROOT / "target/client/player_bg.wasm"
    else:
        store_args = release_env.venom_store_args(env, slot=f"cross-{package_key}-{args.target}")
        command = [
            venom,
            "build",
            entry,
            "--release",
            "--fp-strict",
            *store_args,
            "-o",
            str(artifact),
        ]
        if args.target != host:
            command.extend(["--target", triple])

    return {
        "toolchain": "venom",
        "target": args.target,
        "triple": triple,
        "host": host,
        "package": package_key,
        "entry": entry,
        "mode": (
            "dryRun"
            if args.dry_run
            else "prepare"
            if args.prepare_only
            else "check"
            if args.check
            else "build"
        ),
        "tools": tools,
        "command": command,
        "jobs": args.jobs,
        "output": str(output),
        "lab": str(LAB),
        "artifact": str(artifact),
        "workspaceSha256": sha(ROOT / "workspace.blood"),
    }


def deliver(p, replace, sources=None):
    src = Path(p["artifact"])
    require(src.is_file(), f"Missing build artifact: {src}")
    binary_info(src, p["target"])
    output = Path(p["output"])
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as stage:
        ready = Path(stage) / output.name
        shutil.copy2(src, ready)
        if sources:
            player_sources.mark(ready, sources, ROOT)
        if p["target"] == "macos-arm64":
            release_env.host(ready)
        elif p["target"] == "wasm32":
            release_env.verify(ready)
            release_env.for_game(ready)
        else:
            release_env.verify(ready)
        if p["package"] == "desktop":
            release_env.for_game(ready)
        fmt = binary_info(ready, p["target"])
        raw = ready.read_bytes()
        if p["target"] != "wasm32":
            ready.chmod(0o755)
        p.update(format=fmt, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())
        if replace:
            os.replace(ready, output)
        else:
            os.link(ready, output)


def build(args):
    p = plan(args)
    if args.dry_run:
        return p
    require(
        args.prepare_only or not p["triple"].endswith("-windows-gnu"),
        "This compiler makes programs for Windows with Microsoft's libraries only, which are not here. Run "
        "scripts/native.sh or scripts/build.sh on a Windows PC. To export games for Windows from here, copy that "
        "PC's target/native folder to target/native/windows-x64",
    )
    output = Path(p["output"])
    if not args.prepare_only and not args.check:
        require(
            not output.is_symlink() and (not output.exists() or (args.replace and output.is_file())),
            "Output already exists. Use another path or --replace for a designated binary",
        )
        require(
            output.resolve() != Path(p["artifact"]).resolve(),
            "Choose a destination outside the build cache",
        )
    env = release_env.tool_environment(os.environ)
    with exclusive(LAB):
        if args.prepare_only:
            return p
        artifact = Path(p["artifact"])
        if p["target"] != "wasm32":
            artifact.parent.mkdir(parents=True, exist_ok=True)
        if p["package"] in ("engine", "desktop") and not args.check and p.get("target") == p.get("host"):
            wgpu_script = ROOT / "scripts/wgpu.sh"
            if wgpu_script.is_file():
                subprocess.run([posix_sh(), str(wgpu_script)], cwd=ROOT, env=env, stdout=sys.stderr, check=True)
        sources = None if args.check else player_sources.digests(ROOT, MARKS[p["package"]])
        with disk_room.watched():
            subprocess.run(p["command"], cwd=ROOT, env=env, stdout=sys.stderr, check=True)
        if args.check:
            return p
        deliver(p, args.replace, sources)
    return p


def parse(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument(
        "--package",
        choices=PACKAGES,
        default="engine",
        help="engine (CLI, default), desktop (player-desktop), or web (player-web)",
    )
    parser.add_argument(
        "--output",
        required=True,
        type=Path,
        help="Destination file path (including .exe for windows-x64 or .wasm for wasm32)",
    )
    parser.add_argument("--jobs", type=int, choices=range(1, 33), metavar="1-32", default=2)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Inspect Venom toolchain and print JSON plan")
    mode.add_argument("--prepare-only", action="store_true", help="Validate Venom toolchain without compiling")
    mode.add_argument("--check", action="store_true", help="Run `venom check --all-errors` for the target package")
    parser.add_argument(
        "--bootstrap",
        action="store_true",
        help="Accepted for CLI compatibility; Venom uses sealed BLOOD_STD_STORE",
    )
    parser.add_argument(
        "--replace",
        action="store_true",
        help="Atomically replace an existing output file after validation",
    )
    return parser.parse_args(argv)


if __name__ == "__main__":
    try:
        print(json.dumps(build(parse(sys.argv[1:])), separators=(",", ":")))
    except (ValueError, RuntimeError, OSError, KeyError, subprocess.CalledProcessError) as error:
        print("Cross-build failed: " + str(error), file=sys.stderr)
        raise SystemExit(1)
