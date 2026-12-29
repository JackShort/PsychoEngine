#!/usr/bin/env python3
"""Build the Venom desktop player (`targets/player-desktop`) that export.native packs beside a game.

Locked platform matrix (macOS Intel and Linux musl retired):
  - macos-arm64  (aarch64-apple-darwin)
  - linux-x64    (x86_64-unknown-linux-gnu)
  - linux-arm64  (aarch64-unknown-linux-gnu)
  - windows-x64  (x86_64-pc-windows-gnu)
  - wasm32       (wasm32-unknown-unknown, via scripts/wasm.sh)

Without --target the player is built for this host in `target/native/psychoengine-player`.
Cross-targets are written under `target/native/<target>/`. Each desktop player carries its
notices and a JSON receipt (`psychoengine-player.json`). Stdout is one JSON record.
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
import link_game
import shader_compiler

ROOT = Path(__file__).resolve().parents[1]
NAME = "psychoengine-player"
RECEIPT = NAME + ".json"
NOTICES = "NATIVE-THIRD-PARTY-NOTICES.txt"
ENTRY = "pe_player_desktop.main"
AUTHORING_ENTRY = "pe_player_authoring.main"

# Locked shipping platform matrix (Intel Mac & Linux musl dropped).
# Native Windows builds use `x86_64-pc-windows-msvc` (see `target_triple()`);
# macOS/Linux cross-builds to Windows use `x86_64-pc-windows-gnu`.
TARGETS = {
    "macos-arm64": "aarch64-apple-darwin",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-gnu",
    "wasm32": "wasm32-unknown-unknown",
}


def target_triple(target, here=None):
    here = host() if here is None else here
    if target == "windows-x64" and here == "windows-x64":
        return "x86_64-pc-windows-msvc"
    return TARGETS[target]

# Venom source roots compiled into `targets/player-desktop`.
SOURCES = (
    "workspace.blood",
    "pkg",
    "packages/art",
    "packages/boolean",
    "packages/interface",
    "packages/kernel",
    "packages/overlay",
    "packages/pe-codec",
    "packages/pe-gpu-abi",
    "packages/pe-math",
    "packages/pe-play",
    "packages/pe-linked",
    "packages/pe-menu",
    "packages/pe-plugin",
    "packages/pe-project",
    "packages/pe-script",
    "packages/pe-stage",
    "packages/pe-stock",
    "packages/pe-walk",
    "packages/recipe",
    "packages/render",
    "packages/sound",
    "packages/test-plugin",
    "packages/unwrap",
    "packages/world",
    "plugins",
    "ffi",
    "targets/player-desktop",
)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def host():
    system = {"darwin": "macos", "win32": "windows", "linux": "linux"}.get(sys.platform)
    machine = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}.get(
        platform.machine().lower()
    )
    key = f"{system}-{machine}" if system and machine else None
    require(
        key in TARGETS and key != "wasm32",
        f"Unsupported desktop player host: {sys.platform} on {platform.machine()} "
        "(supported hosts: macos-arm64, linux-x64, linux-arm64, windows-x64)",
    )
    return key


def folder(target):
    return ROOT / "target/native" / ("" if target == host() else target)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def source_digest(root=ROOT):
    """SHA-256 over the path and digest of each Venom source file the player is compiled from."""
    names = []
    for entry in SOURCES:
        path = root / entry
        if path.is_file():
            names.append(entry)
            continue
        if not path.is_dir():
            continue
        for at, dirs, files in os.walk(path):
            dirs[:] = [d for d in dirs if not d.startswith(".") and d not in ("tests", "target", "lib")]
            names += [
                (Path(at) / f).relative_to(root).as_posix()
                for f in files
                if not f.startswith(".")
            ]
    state = hashlib.sha256()
    link = link_game.configured()
    if link:
        state.update(("linked:" + link.digest + "\n").encode())
    for name in sorted(set(names), key=str.encode):
        state.update((name + "\0" + sha((root / name).read_bytes()) + "\n").encode())
    return state.hexdigest()


def version(root=ROOT):
    stamped = os.environ.get("PSYCHOENGINE_BUILD_VERSION", "").strip()
    if stamped:
        return stamped
    lib_blood = root / "packages/engine/src/lib.blood"
    if lib_blood.is_file():
        text = lib_blood.read_text(encoding="utf-8")
        if m := re.search(r'^pub\s+const\s+ENGINE_VERSION\s*:\s*str\s*=\s*"([^"]+)"', text, re.M):
            return m[1]
    return "0.2.0-venom"


def receipt(target, triple, player, notices, source):
    return {
        "schema": 1,
        "toolchain": "venom",
        "target": target,
        "triple": triple,
        "version": version(),
        "bytes": len(player),
        "sha256": sha(player),
        "noticesSha256": sha(notices),
        "sourceSha256": source,
    }


def write_notices(triple, out_path):
    """Generate third-party notices via scripts/native_notices.py (with offline fallback)."""
    notices_script = ROOT / "scripts/native_notices.py"
    if notices_script.is_file():
        proc = subprocess.run(
            [sys.executable, "-B", str(notices_script), "--target", triple, "--output", str(out_path)],
            cwd=ROOT,
            stdout=sys.stderr,
            stderr=subprocess.PIPE,
            text=True,
        )
        if proc.returncode == 0 and out_path.is_file():
            return
        if proc.stderr:
            print(f"note: native_notices.py fallback ({proc.stderr.strip()})", file=sys.stderr)

    parts = [
        f"PsychoEngine Venom desktop player for {triple}",
        "=" * (37 + len(triple)),
        "",
        "Pure-Venom desktop player (targets/player-desktop) with isolated C-FFI shims",
        "(SDL3, wgpu, codecs, OpenSSL/net-tls, POSIX/Win32 crash handler).",
        "",
    ]
    for candidate in (ROOT / "LICENSE", ROOT / "THIRD-PARTY-NOTICES.txt"):
        if candidate.is_file():
            parts.append(candidate.read_text(encoding="utf-8", errors="replace").rstrip())
            parts.append("")
    out_path.write_text("\n".join(parts) + "\n", encoding="utf-8")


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


def native(binary, jobs=None, entry=ENTRY):
    env = release_env.tool_environment(os.environ)
    venom = resolve_venom_bin(env["VENOM_BIN"])
    env["VENOM_BIN"] = venom
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    require(Path(env["BLOOD_STD_STORE"]).is_dir(), f"Venom std-store not found at BLOOD_STD_STORE={env['BLOOD_STD_STORE']}")

    # A Venom database records its source checkout. Reusing a stock
    # database can build that checkout instead of the staged game, even
    # when the compiler's working directory points at the linked sources.
    link = link_game.configured()
    db_dir = Path(env.get("VENOM_DB") or ROOT / "target/venom-db")

    mac = sys.platform == "darwin"
    built = binary.with_name(binary.stem + ".unstripped" + binary.suffix)
    built.unlink(missing_ok=True)

    cmd = [
        venom,
        "build",
        entry,
        "--release",
        "--fp-strict",
        "-o",
        str(built),
    ]
    if mac:
        # The compiler drops the names of functions unless asked. crash_symbols.py and samples of
        # a running player read them from the copy kept below, and the player itself is stripped.
        cmd.append("--symbols")
    print(f"==> [native] Building Venom player-desktop ({entry} --release --fp-strict)...", file=sys.stderr)
    with link_game.native_workspace(ROOT, SOURCES) as workspace:
        if link:
            db_dir = workspace / "target/linked-player-db"
        db_dir.mkdir(parents=True, exist_ok=True)
        subprocess.run([*cmd, "--db", str(db_dir)], cwd=workspace, check=True, stdout=sys.stderr, env=env)
    require(built.is_file(), f"Venom build did not produce {built}")
    if link and entry == ENTRY:
        link.verify_player(built)

    if built.suffix == ".exe":
        release_env.windows_stack(built)
        release_env.windowed(built)
    if os.name == "nt":
        shader_compiler.make_way(binary)

    fresh = binary.with_name(binary.stem + ".new" + binary.suffix)
    shutil.copy2(built, fresh)
    libraries = {}
    if mac:
        import macos_runtime
        subprocess.run(["strip", "-S", "-x", str(fresh)], check=True, stdout=sys.stderr)
        libraries = macos_runtime.relocate(fresh)
        shutil.copy2(built, binary.with_name(binary.name + ".symbols"))
    built.unlink(missing_ok=True)
    os.chmod(fresh, 0o755)
    os.replace(fresh, binary)
    return libraries


def cross(target, binary, jobs):
    subprocess.run(
        [
            sys.executable,
            "-B",
            str(ROOT / "scripts/cross_build.py"),
            "--package",
            "desktop",
            "--target",
            target,
            "--output",
            str(binary),
            "--jobs",
            str(jobs or 2),
            "--replace",
        ],
        cwd=ROOT,
        check=True,
        stdout=sys.stderr,
    )


def build_wasm():
    source = source_digest()
    cmd = ["sh", str(ROOT / "scripts/wasm.sh"), "web"]
    try:
        subprocess.run(cmd, cwd=ROOT, check=True, stdout=sys.stderr)
    except FileNotFoundError:
        sh_bin = posix_sh()
        if sh_bin == "sh":
            raise
        subprocess.run([sh_bin, *cmd[1:]], cwd=ROOT, check=True, stdout=sys.stderr)
    wasm_path = ROOT / "target/client/player_bg.wasm"
    require(wasm_path.is_file(), f"Wasm build did not produce {wasm_path}")
    raw = wasm_path.read_bytes()
    return {
        "schema": 1,
        "toolchain": "venom",
        "target": "wasm32",
        "triple": TARGETS["wasm32"],
        "version": version(),
        "bytes": len(raw),
        "sha256": sha(raw),
        "sourceSha256": source,
        "player": str(wasm_path),
        "loader": str(ROOT / "target/client/player.js"),
    }


def build(target, jobs=None, self_test=False, game_only=False):
    require(
        target in TARGETS,
        f"Unsupported target '{target}'. Locked platform matrix: {', '.join(TARGETS)}",
    )
    if target == "wasm32":
        return build_wasm()

    here = host()
    triple = target_triple(target, here)
    out = folder(target)
    out.mkdir(parents=True, exist_ok=True)
    binary = out / (NAME + (".exe" if target.startswith("windows-") else ""))
    (out / RECEIPT).unlink(missing_ok=True)

    source = source_digest()
    link = link_game.configured()
    require(not link or target == here, "Build a linked native player on the target host")
    libraries = {}
    if target == here:
        libraries = native(binary, jobs, entry=ENTRY)
    else:
        cross(target, binary, jobs)

    release_env.verify(binary)
    release_env.for_game(binary)
    write_notices(triple, out / NOTICES)

    runtime_dlls = {}
    if target.startswith("windows-"):
        arch = target.split("-")[1]
        sdl_dll = ROOT / "ffi/sdl3/vendor" / target / "lib/SDL3.dll"
        if sdl_dll.is_file():
            dst_sdl = out / "SDL3.dll"
            if os.name == "nt":
                shader_compiler.make_way(dst_sdl)
            shutil.copy2(sdl_dll, dst_sdl)
        vc_proc = subprocess.run(
            [
                sys.executable,
                "-B",
                str(ROOT / "scripts/vc_runtime.py"),
                "--binary",
                str(binary),
                "--output",
                str(out),
                "--arch",
                arch,
                "--notices",
                str(out / NOTICES),
            ],
            cwd=ROOT,
            check=True,
            stdout=subprocess.PIPE,
            text=True,
        )
        vc_out = vc_proc.stdout if isinstance(getattr(vc_proc, "stdout", None), str) else ""
        if vc_out.strip():
            runtime_dlls = json.loads(vc_out).get("runtimeDlls") or {}
        subprocess.run(
            [
                sys.executable,
                "-B",
                str(ROOT / "scripts/shader_compiler.py"),
                "--output",
                str(out),
                "--arch",
                arch,
                "--notices",
                str(out / NOTICES),
            ],
            cwd=ROOT,
            check=True,
            stdout=sys.stderr,
        )

    authoring_binary = None
    if target == here and not game_only:
        authoring_dir = out / "authoring"
        authoring_dir.mkdir(parents=True, exist_ok=True)
        if target.startswith("windows-"):
            sdl_dll = ROOT / "ffi/sdl3/vendor" / target / "lib/SDL3.dll"
            if sdl_dll.is_file():
                dst_sdl = authoring_dir / "SDL3.dll"
                if os.name == "nt":
                    shader_compiler.make_way(dst_sdl)
                shutil.copy2(sdl_dll, dst_sdl)
        authoring_binary = authoring_dir / (NAME + (".exe" if target.startswith("windows-") else ""))
        native(authoring_binary, jobs, entry=AUTHORING_ENTRY)
        release_env.verify(authoring_binary)
        if target.startswith("windows-"):
            subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(ROOT / "scripts/vc_runtime.py"),
                    "--binary",
                    str(authoring_binary),
                    "--output",
                    str(authoring_dir),
                    "--arch",
                    target.split("-")[1],
                ],
                cwd=ROOT,
                check=True,
                stdout=sys.stderr,
            )

    require(source_digest() == source, "The player's source changed during the build. Run it again")
    record = receipt(target, triple, binary.read_bytes(), (out / NOTICES).read_bytes(), source)
    if link:
        link.verify_player(binary)
        record["linkedGame"] = link.digest
    if libraries:
        record["dylibs"] = libraries
    if runtime_dlls:
        record["runtimeDlls"] = runtime_dlls
    (out / RECEIPT).write_bytes((json.dumps(record, indent=2) + "\n").encode())

    result = dict(record, player=str(binary))
    if authoring_binary is not None:
        result["authoringPlayer"] = str(authoring_binary)
    if self_test and target == here:
        print("==> [native] Running --headless --self-test...", file=sys.stderr)
        subprocess.run([str(binary), "--headless", "--self-test"], cwd=ROOT, check=True, stdout=sys.stderr)
        result["selfTest"] = True
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--target",
        default="native",
        choices=["native", *TARGETS.keys()],
        help="native (default), macos-arm64, linux-x64, linux-arm64, windows-x64, or wasm32",
    )
    parser.add_argument("--jobs", type=int, help="Parallel compile jobs hint")
    parser.add_argument(
        "--game-only",
        action="store_true",
        help="Accepted for compatibility; Venom builds one unified player-desktop target",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run `<player> --headless --self-test` after a native host build",
    )
    args = parser.parse_args()
    target = host() if args.target == "native" else args.target
    print(json.dumps(build(target, args.jobs, self_test=args.self_test, game_only=args.game_only)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit("Player build failed: " + str(error))
