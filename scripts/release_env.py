"""Keep host-specific Rust source paths out of distributable binaries.

Used by scripts/build.sh, scripts/wasm.sh and the built-in package builders.
Cargo's encoded option preserves whitespace and existing target flags.
"""
import os
import re
import struct
import sys
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SEP = "\x1f"
# The build scripts of crates/pe and crates/desktop ask for this much.
WINDOWS_STACK = 8 << 20
# Part of the path tracer's own shader. Only an authoring player holds it.
TRACER = b"fn path_trace("
# Begins a line of every other tool that only an authoring player holds.
MARK = b"pe-authoring-only: "


def mappings(env):
    home = Path(env.get("HOME") or env.get("USERPROFILE") or Path.home())
    # Last matching prefix wins in rustc. Specific roots override home.
    pairs = [(home, "/user"),
             (ROOT, "/psychoengine"),
             (env.get("CARGO_HOME") or home / ".cargo", "/cargo"),
             (env.get("RUSTUP_HOME") or home / ".rustup", "/rustup"),
             (env.get("CARGO_TARGET_DIR") or ROOT / "target", "/build")]
    result = {}
    for raw, normalized in pairs:
        path = Path(raw).absolute()
        for item in [path, path.resolve()]:
            if item.parent == item:
                continue
            if "=" in str(item) or SEP in str(item):
                raise ValueError("Unsupported delimiter in Rust build path")
            result[str(item)] = normalized
    return sorted(result.items(), key=lambda item: len(item[0]))


def flags(env):
    return [f"--remap-path-prefix={src}={dst}" for src, dst in mappings(env)]


def tool_environment(env):
    env = dict(env)
    if sys.platform == "darwin" and "DYLD_FALLBACK_LIBRARY_PATH" not in env:
        # A system shell or Python launcher removes DYLD variables on macOS.
        # rust-objcopy must be able to load its toolchain's LLVM library.
        directory = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True, env=env).strip()) / "lib"
        if (directory / "libLLVM.dylib").is_file():
            env["DYLD_FALLBACK_LIBRARY_PATH"] = os.pathsep.join((str(directory), "/usr/local/lib", "/usr/lib"))
    return env


def for_cargo(env, wasm=False, extra=()):
    env = tool_environment(env)
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        args = [v for v in env["CARGO_ENCODED_RUSTFLAGS"].split(SEP) if v]
    elif "RUSTFLAGS" in env:
        args = env["RUSTFLAGS"].split()
    elif wasm:
        args = env.get("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS", "").split()
    else:
        args = []
    env["CARGO_ENCODED_RUSTFLAGS"] = SEP.join([*args, *flags(env), *extra])
    return env


def windows_stack(path):
    """Read the main thread's stack reserve from a PE32+ header and refuse a small one."""
    with Path(path).open("rb") as f:
        head = f.read(64)
        if len(head) < 64 or head[:2] != b"MZ":
            raise ValueError("Missing Windows executable header")
        f.seek(struct.unpack_from("<I", head, 60)[0])
        pe = f.read(24 + 80)
    if len(pe) < 104 or pe[:4] != b"PE\0\0" or pe[24:26] != b"\x0b\x02":
        raise ValueError("Expected a PE32+ executable")
    reserve = struct.unpack_from("<Q", pe, 24 + 72)[0]
    if reserve < WINDOWS_STACK:
        raise ValueError(f"{Path(path).name} reserves {reserve} bytes of main-thread stack, below {WINDOWS_STACK}. "
                         "Check the stack flag in the crate's build.rs.")
    return reserve


def verify(path):
    """Fail packaging if a local Rust path still occurs. No leaked paths in logs."""
    data = Path(path).read_bytes()
    for src, kind in mappings(os.environ):
        if any(os.fsencode(src + slash) in data for slash in ("/", "\\")):
            raise ValueError(f"{Path(path).name} contains an absolute local path ({kind}). Rebuild using scripts/build.sh.")


def for_game(path):
    """Fail packaging if a player that ships with games holds an authoring tool.

    The texts are lines of the tools' shaders, the same ones that
    crates/engine/src/desktop.rs looks for."""
    data = Path(path).read_bytes()
    if TRACER in data:
        raise ValueError(f"{Path(path).name} holds the path tracer, which no game ships with. Build it without the feature path-tracer.")
    if tool := re.search(re.escape(MARK) + rb"([a-z0-9-]+)", data):
        name = tool[1].decode()
        raise ValueError(f"{Path(path).name} holds the authoring tool {name}, which no game ships with. Build it without the feature that brings it.")


def host(path):
    """On Apple targets the linker adds its own absolute object paths."""
    path = Path(path)
    if os.name == "nt" and not path.suffix:
        path = path.with_name(path.name + ".exe")
    if sys.platform == "darwin":
        with tempfile.TemporaryDirectory(dir=path.parent) as folder:
            dest = Path(folder) / path.name
            subprocess.run(["strip", "-S", "-x", "-o", dest, path], check=True)
            verify(dest)
            os.replace(dest, path)
    else:
        if path.suffix == ".exe":
            windows_stack(path)
        verify(path)


def run(command, args, env):
    if os.name == "nt":
        # exec on Windows starts a second process and ends this one at once,
        # so the calling script would go on before the build had finished.
        raise SystemExit(subprocess.run([command, *args], env=env).returncode)
    os.execvpe(command, [command, *args], env)


if __name__ == "__main__":
    command, *rest = sys.argv[1:]
    if command == "verify":
        for path in rest:
            verify(path)
    elif command == "game":
        for path in rest:
            verify(path)
            for_game(path)
    elif command == "host":
        host(*rest)
    elif command == "stack":
        for path in rest:
            print(windows_stack(path), path)
    elif command == "rustc":
        run(command, [*flags(os.environ), *rest], tool_environment(os.environ))
    elif command == "cargo-web-threads":
        extra = (ROOT / "scripts/wasm-threads.flags").read_text(encoding="utf-8").split()
        run("cargo", [*rest, "-Zbuild-std=std,panic_abort"], for_cargo(os.environ, True, extra))
    elif command == "cargo":
        env = for_cargo(os.environ, "wasm32-unknown-unknown" in rest)
        run(command, rest, env)
    else:
        raise SystemExit("Expected verify, game, host, stack, rustc or cargo")
