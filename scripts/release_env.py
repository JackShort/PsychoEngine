"""Keep host-specific Venom build paths and authoring-only tools out of distributable binaries.

Used by scripts/build.sh, scripts/wasm.sh, scripts/native_player.py, and scripts/cross_build.py.
Zero Cargo or Rustup dependencies.
"""
import os
import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SEP = "\x1f"
# Required Windows main-thread stack reserve (8 MiB) for PE32+ executables.
WINDOWS_STACK = 8 << 20
# Part of the authoring path tracer's full WGSL shader. Shipping players must not include it.
TRACER = b"fn path_trace("
# Minimal 1-line stub present in unified Wave 3A `packages/render/src/path_tracer.blood`
# (pipeline descriptor placeholder; contains no path-tracing kernel logic).
VENOM_TRACER_STUB = (
    b"@compute @workgroup_size(8, 8) fn path_trace(@builtin(global_invocation_id) id: vec3<u32>) "
    b"{ let _x = id.xy; }"
)
# Begins a line of every authoring-only tool shader/module that never ships in players.
MARK = b"pe-authoring-only: "


def resolve_venom(env=None):
    """Return (venom_bin, std_store) paths as in scripts/venom.pin."""
    e = os.environ if env is None else env
    home = Path(e.get("HOME") or e.get("USERPROFILE") or Path.home())
    pin = (Path(__file__).parent / "venom.pin").read_text()
    name = next(line[5:].strip() for line in pin.splitlines() if line.startswith("name="))
    chosen = home / ".blood/toolchains" / name
    default_bin = chosen / ("venom.exe" if os.name == "nt" else "venom")
    venom = e.get("VENOM_BIN", "").strip() or str(default_bin)
    store = e.get("BLOOD_STD_STORE", "").strip() or str(chosen / "std-store")
    return venom, store


def mappings(env):
    home = Path(env.get("HOME") or env.get("USERPROFILE") or Path.home())
    venom, store = resolve_venom(env)
    pairs = [
        (home, "/user"),
        (ROOT, "/psychoengine"),
        (home / ".blood", "/venom"),
        (Path(venom).parent, "/venom-bin"),
        (Path(store), "/venom-std"),
        (ROOT / "target", "/build"),
    ]
    result = {}
    for raw, normalized in pairs:
        path = Path(raw).absolute()
        for item in (path, path.resolve()):
            if item.parent == item:
                continue
            if "=" in str(item) or SEP in str(item):
                raise ValueError("Unsupported delimiter in Venom build path")
            result[str(item)] = normalized
    return sorted(result.items(), key=lambda item: len(item[0]))


def tool_environment(env):
    env = dict(env)
    venom, store = resolve_venom(env)
    env["VENOM_BIN"] = venom
    env["BLOOD_STD_STORE"] = store
    env.setdefault("ENGINE_HOME", str(ROOT))
    parts = [p for p in env.get("PATH", "").split(os.pathsep) if p]
    extras = [
        str(Path(venom).parent),
        str(Path(env.get("HOME") or env.get("USERPROFILE") or Path.home()) / ".blood/bin"),
        "/opt/homebrew/opt/lld@22/bin",
        "/opt/homebrew/opt/lld/bin",
        "/opt/homebrew/bin",
    ]
    if os.name == "nt":
        sdl_lib = ROOT / "ffi/sdl3/vendor/windows-x64/lib"
        if sdl_lib.is_dir():
            extras.append(str(sdl_lib))
        tools_dir = ROOT.parent / "PsychoEngine-tools"
        for candidate in sorted(tools_dir.glob("llvm-*/bin"), reverse=True) if tools_dir.is_dir() else []:
            if (candidate / "clang.exe").is_file():
                extras.append(str(candidate))
                break
        prog_llvm = Path(env.get("ProgramFiles", r"C:\Program Files")) / "LLVM/bin"
        if (prog_llvm / "clang.exe").is_file():
            extras.append(str(prog_llvm))
    for extra in extras:
        if Path(extra).is_dir() and extra not in parts:
            parts.insert(0, extra)
    env["PATH"] = os.pathsep.join(parts)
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
        raise ValueError(
            f"{Path(path).name} reserves {reserve} bytes of main-thread stack, below {WINDOWS_STACK}."
        )
    return reserve


def windowed(path):
    """Refuse a player that Windows opens a console for. `export.native` refuses it as well."""
    with Path(path).open("rb") as f:
        head = f.read(64)
        f.seek(struct.unpack_from("<I", head, 60)[0])
        subsystem = struct.unpack_from("<H", f.read(24 + 70), 24 + 68)[0]
    if subsystem != 2:
        raise ValueError(f"{Path(path).name} is linked for subsystem {subsystem}, not as a windowed program (2).")


def verify(path):
    """Fail packaging if a local host path still occurs inside a compiled binary."""
    data = Path(path).read_bytes()
    for src, kind in mappings(os.environ):
        # On Windows some tools write C:/Users for C:\Users.
        if any(os.fsencode(form + slash) in data for form in (src, Path(src).as_posix()) for slash in ("/", "\\")):
            raise ValueError(
                f"{Path(path).name} contains an absolute local path ({kind}). Rebuild using scripts/build.sh."
            )


def for_game(path):
    """Fail packaging if a player that ships with games holds an authoring tool.

    Matches `packages/engine/src/desktop.blood::scan_authoring_markers`.
    """
    data = Path(path).read_bytes()
    scrubbed = data.replace(VENOM_TRACER_STUB, b"")
    if TRACER in scrubbed:
        raise ValueError(
            f"{Path(path).name} holds the path tracer, which no game ships with."
        )
    if tool := re.search(re.escape(MARK) + rb"([a-z0-9-]+)", data):
        name = tool[1].decode()
        raise ValueError(
            f"{Path(path).name} holds the authoring tool {name}, which no game ships with."
        )


def host(path):
    """Strip debug/local object paths on Apple targets (and re-sign ad-hoc on ARM64), then verify."""
    path = Path(path)
    if os.name == "nt" and not path.suffix:
        path = path.with_name(path.name + ".exe")
    if sys.platform == "darwin":
        with tempfile.TemporaryDirectory(dir=path.parent) as folder:
            dest = Path(folder) / path.name
            subprocess.run(["strip", "-S", "-x", "-o", str(dest), str(path)], check=True)
            ident = path.name.removesuffix(".new")
            subprocess.run(
                ["codesign", "--force", "--sign", "-", "--identifier", ident, str(dest)],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            verify(dest)
            os.replace(dest, path)
    else:
        if path.suffix == ".exe":
            windows_stack(path)
        verify(path)


def wasm_threads_flags():
    """Return the shared-memory / atomics WebAssembly flag list from scripts/wasm-threads.flags."""
    return (ROOT / "scripts/wasm-threads.flags").read_text(encoding="utf-8").split()


def run(command, args, env):
    if os.name == "nt":
        raise SystemExit(subprocess.run([command, *args], env=env).returncode)
    os.execvpe(command, [command, *args], env)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("Expected verify, game, host, stack or venom")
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
    elif command == "venom-web-threads":
        env = tool_environment(os.environ)
        env["PE_WEB_THREADS"] = "1"
        env["PE_WASM_THREADS_FLAGS"] = " ".join(wasm_threads_flags())
        run(env["VENOM_BIN"], rest, env)
    elif command == "venom":
        env = tool_environment(os.environ)
        run(env["VENOM_BIN"], rest, env)
    else:
        raise SystemExit("Expected verify, game, host, stack, venom or venom-web-threads")
