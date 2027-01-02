"""Keep host-specific Venom build paths and authoring-only tools out of distributable binaries.

Used by scripts/build.sh, scripts/wasm.sh, scripts/native_player.py, and scripts/cross_build.py.
Zero Cargo or Rustup dependencies.
"""
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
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


def _is_within(path, root):
    try:
        Path(path).resolve().relative_to(Path(root).resolve())
        return True
    except (OSError, ValueError):
        return False


def _ensure_private_dir(path):
    path = Path(path)
    try:
        path.mkdir(parents=True, exist_ok=True)
        if os.name != "nt":
            os.chmod(path, 0o700)
    except OSError:
        pass
    return path


def discover_libllvm(env=None, *, platform_name=None, search_paths=None):
    """Locate an in-process libLLVM shared library (`BLOOD_LIBLLVM`) if not already configured."""
    e = os.environ if env is None else env
    existing = e.get("BLOOD_LIBLLVM", "").strip()
    if existing:
        return existing
    plat = sys.platform if platform_name is None else platform_name
    if plat == "win32":
        dll_env = e.get("BLOOD_LLVM_DLL", "").strip()
        if dll_env:
            return dll_env
        candidates = []
        if search_paths is not None:
            candidates.extend(Path(p) for p in search_paths)
        else:
            clang = shutil.which("clang.exe", path=e.get("PATH")) or shutil.which("clang", path=e.get("PATH"))
            if clang:
                candidates.append(Path(clang).parent / "LLVM-C.dll")
            tools_dir = ROOT.parent / "PsychoEngine-tools"
            if tools_dir.is_dir():
                for cand in sorted(tools_dir.glob("llvm-*/bin/LLVM-C.dll"), reverse=True):
                    candidates.append(cand)
                candidates.append(tools_dir / "llvm/bin/LLVM-C.dll")
            prog_llvm = Path(e.get("ProgramFiles", r"C:\Program Files")) / "LLVM/bin/LLVM-C.dll"
            candidates.append(prog_llvm)
            user_profile = e.get("USERPROFILE", "").strip()
            if user_profile:
                candidates.append(Path(user_profile) / "scoop/apps/llvm/current/bin/LLVM-C.dll")
        for cand in candidates:
            if cand.is_file():
                return str(cand)
        return None

    if plat == "darwin":
        if search_paths is not None:
            candidates = [Path(p) for p in search_paths]
        else:
            candidates = [
                Path("/opt/homebrew/opt/llvm@23/lib/libLLVM.dylib"),
                *sorted(Path("/opt/homebrew/opt/llvm@23/lib").glob("libLLVM-*.dylib"), reverse=True),
                Path("/opt/homebrew/opt/llvm@22/lib/libLLVM.dylib"),
                Path("/opt/homebrew/opt/llvm/lib/libLLVM.dylib"),
                Path("/usr/local/opt/llvm@23/lib/libLLVM.dylib"),
                *sorted(Path("/usr/local/opt/llvm@23/lib").glob("libLLVM-*.dylib"), reverse=True),
                Path("/usr/local/opt/llvm@22/lib/libLLVM.dylib"),
                Path("/usr/local/opt/llvm/lib/libLLVM.dylib"),
            ]
        for cand in candidates:
            if cand.name == "libLLVM-C.dylib":
                continue
            if cand.is_file():
                return str(cand)
        return None

    # Linux / POSIX
    if search_paths is not None:
        candidates = [Path(p) for p in search_paths]
    else:
        candidates = [
            Path("/usr/lib/llvm-23/lib/libLLVM.so"),
            *sorted(Path("/usr/lib/llvm-23/lib").glob("libLLVM-*.so*")),
            Path("/usr/lib/llvm-22/lib/libLLVM.so"),
            *sorted(Path("/usr/lib/llvm-22/lib").glob("libLLVM-*.so*")),
            *sorted(Path("/usr/lib").glob("llvm-*/lib/libLLVM.so"), reverse=True),
            *sorted(Path("/usr/lib/x86_64-linux-gnu").glob("libLLVM-23.so*")),
            *sorted(Path("/usr/lib/x86_64-linux-gnu").glob("libLLVM-22.so*")),
            *sorted(Path("/usr/lib/aarch64-linux-gnu").glob("libLLVM-23.so*")),
            *sorted(Path("/usr/lib/aarch64-linux-gnu").glob("libLLVM-22.so*")),
            *sorted(Path("/usr/lib64").glob("libLLVM.so*")),
        ]
    for cand in candidates:
        if cand.is_file():
            return str(cand)
    return None


def blood_cache_dir(env=None, *, root=ROOT, create=True):
    """Return an external 0700 Blood cache directory outside `root`."""
    e = os.environ if env is None else env
    raw = e.get("BLOOD_CACHE_DIR", "").strip()
    if raw:
        candidate = Path(raw).expanduser()
        if not _is_within(candidate, root):
            return _ensure_private_dir(candidate) if create else candidate

    home = Path(e.get("HOME") or e.get("USERPROFILE") or Path.home())
    if os.name == "nt":
        base = Path(e.get("LOCALAPPDATA") or (home / "AppData/Local"))
        candidate = base / "psychoengine-blood"
    else:
        xdg = e.get("XDG_CACHE_HOME", "").strip()
        candidate = (Path(xdg) if xdg else (home / ".cache")) / "psychoengine-blood"
        if _is_within(candidate, root):
            candidate = home / ".cache" / "psychoengine-blood"
        if _is_within(candidate, root):
            uid = os.getuid() if hasattr(os, "getuid") else 0
            candidate = Path(tempfile.gettempdir()) / f"psychoengine-blood-{uid}"
    return _ensure_private_dir(candidate) if create else candidate


def venom_store_args(env=None, *, slot="main"):
    """Return `['--db', ...]` when `VENOM_DB` is explicitly set, else `['--slot', slot]`."""
    e = os.environ if env is None else env
    explicit_db = e.get("VENOM_DB", "").strip()
    if explicit_db:
        Path(explicit_db).mkdir(parents=True, exist_ok=True)
        return ["--db", explicit_db]
    return ["--slot", slot]


def clone_file(src, dst):
    """Copy `src` to `dst`, using APFS copy-on-write clone on macOS when possible."""
    src = Path(src)
    dst = Path(dst)
    dst.parent.mkdir(parents=True, exist_ok=True)
    if sys.platform == "darwin":
        dst.unlink(missing_ok=True)
        proc = subprocess.run(
            ["/bin/cp", "-c", "-p", str(src), str(dst)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if proc.returncode == 0 and dst.is_file():
            return dst
    shutil.copy2(src, dst)
    return dst


def cleanup_publish_locks(*paths):
    """Unlink any `<binary>.publish.lock` sidecar left by Venom so codesign never fails."""
    for item in paths:
        if not item:
            continue
        p = Path(item)
        lock = p.with_name(p.name + ".publish.lock")
        try:
            lock.unlink(missing_ok=True)
        except OSError:
            pass


# The compiler keeps 10 GiB of everything by default, of all checkouts together. One checkout whose tests have run
# takes 20 to 30, so each run threw out what the next one needed.
CACHE_LEAST_GB = 12
CACHE_MOST_GB = 40
UNUSED_ATOMIC_DAYS = 7
CACHE_LOOK_HOURS = 24
CACHE_BUSY_MINUTES = 15


def cache_max_gb(cache, env=None):
    """How many GiB the compiler's cache may take: more where the disk has room. 0 is no limit.

    It shrinks as the disk fills up, so the cache gives back space that something else needs.
    `scripts/with-env` has the same rule in shell.
    """
    e = os.environ if env is None else env
    for name in ("PE_CACHE_MAX_GB", "BLOOD_CACHE_MAX_GB"):
        said = e.get(name, "").strip().lower()
        if said in ("0", "off", "none"):
            return 0
        try:
            if said and float(said) > 0:
                return float(said)
        except ValueError:
            pass
    try:
        free = shutil.disk_usage(cache).free >> 30
    except OSError:
        return CACHE_LEAST_GB
    return min(CACHE_MOST_GB, CACHE_LEAST_GB + free // 2)


def _trim_with_compiler(cache, max_gb, dry_run, env):
    """Let the compiler trim `cache` to `max_gb` GiB and return its report, or say why it did not.

    Only the compiler knows which stores a build or an editor is using: each holds a lease on
    `v1/ws/<key>/f<N>/.prune.lock` and `objs/.leases` for as long as it runs. Nothing else here may delete in a cache.
    """
    venom, store = resolve_venom(env)
    if not Path(venom).is_file():
        return None, f"no compiler at {venom}"
    cmd = [venom, "cache", "prune", "--max-gb", str(int(max_gb)), "--json"]
    if dry_run:
        cmd.append("--dry-run")
    run_env = {**env, "BLOOD_CACHE_DIR": str(cache), "BLOOD_STD_STORE": store}
    proc = subprocess.run(cmd, env=run_env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
    try:
        report = json.loads(proc.stdout)
    except ValueError:
        report = None
    if proc.returncode != 0 or not isinstance(report, dict):
        said = (proc.stderr or proc.stdout).strip().splitlines()
        return None, said[-1] if said else f"the compiler ended with {proc.returncode}"
    return report, None


def _trim_unused_atomic(target, now, dry_run, env):
    """Empty the caches of the threaded web player (`wasm_stage.py`) that compilers of the past left behind."""
    freed = 0
    for folder in sorted(target.glob("atomic-*")):
        try:
            used = max(p.stat().st_mtime for p in (folder, folder / "objs", folder / ".prune.lock") if p.exists())
        except (OSError, ValueError):
            continue
        if folder.is_symlink() or not folder.is_dir() or now - used < UNUSED_ATOMIC_DAYS * 86400:
            continue
        report, _ = _trim_with_compiler(folder, 0, dry_run, env)
        freed += report["freed_bytes"] if report else 0
    return freed


def _cache_may_be_over(stamp, free, max_bytes, now):
    """Whether the cache may have outgrown its limit since the compiler last looked.

    It can have grown by no more than the disk has lost since then. What other programs deleted meanwhile hides
    growth, so the compiler looks once a day in any case.
    """
    try:
        age = now - stamp.stat().st_mtime
        last = json.loads(stamp.read_text(encoding="utf-8"))
        remaining, room = int(last["remaining"]), int(last["free"])
    except (OSError, ValueError, TypeError, KeyError):
        return True
    if age >= CACHE_LOOK_HOURS * 3600:
        return True
    # Running builds kept it over the limit. Looking takes seconds, so not at every build.
    if remaining > max_bytes and age < CACHE_BUSY_MINUTES * 60:
        return False
    return remaining + max(0, room - free) > max_bytes


def prune_blood_cache(cache_dir=None, *, max_gb=None, dry_run=False, auto=False, env=None):
    """Have the compiler trim its cache to `max_gb`. With `auto` only when it may be over that."""
    e = dict(os.environ if env is None else env)
    target = Path(cache_dir) if cache_dir is not None else blood_cache_dir(e, create=False)
    unlimited = False
    if max_gb is None:
        max_gb = cache_max_gb(target, e)
        unlimited = max_gb == 0
    max_bytes = int(max_gb) << 30
    result = {
        "cacheDir": str(target),
        "maxBytes": max_bytes,
        "totalBytes": 0,
        "freedBytes": 0,
        "dryRun": bool(dry_run),
        "busyStores": 0,
        "skipped": None,
        "failed": None,
    }
    if unlimited or (auto and e.get("PE_CACHE_AUTO_PRUNE", "1") == "0"):
        result["skipped"] = "disabled"
        return result
    if not target.is_dir():
        result["skipped"] = "missing"
        return result

    stamp = target / ".pe-prune-stamp"
    now = time.time()
    if auto and not _cache_may_be_over(stamp, shutil.disk_usage(target).free, max_bytes, now):
        result["skipped"] = "under_limit"
        return result

    unused = _trim_unused_atomic(target, now, dry_run, e)
    report, failed = _trim_with_compiler(target, max_gb, dry_run, e)
    result["freedBytes"] = unused
    if report is None:
        result["failed"] = failed
        return result
    result["freedBytes"] += report["freed_bytes"]
    result["totalBytes"] = report["remaining_bytes"]
    result["busyStores"] = report.get("skipped_busy_stores", 0)
    if not dry_run:
        last = {"remaining": report["remaining_bytes"], "free": shutil.disk_usage(target).free}
        try:
            stamp.write_text(json.dumps(last) + "\n", encoding="utf-8")
        except OSError as error:
            result["failed"] = f"cannot write {stamp.name}: {error.strerror}"
    return result


def tool_environment(env):
    env = dict(env)
    venom, store = resolve_venom(env)
    env["VENOM_BIN"] = venom
    env["BLOOD_STD_STORE"] = store
    env.setdefault("ENGINE_HOME", str(ROOT))
    if env.get("BLOOD_DB") == "":
        env.pop("BLOOD_DB", None)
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
    libllvm = discover_libllvm(env)
    if libllvm:
        env.setdefault("BLOOD_LIBLLVM", libllvm)
        if os.name == "nt":
            env.setdefault("BLOOD_LLVM_DLL", libllvm)
        elif sys.platform == "darwin" and not env.get("BLOOD_CC") and not env.get("BLOOD_DEV_CC"):
            env["BLOOD_DEV_CC"] = "libllvm"
    env["BLOOD_CACHE_DIR"] = str(blood_cache_dir(env))
    if not env.get("BLOOD_CACHE_MAX_GB"):
        env["BLOOD_CACHE_MAX_GB"] = str(int(cache_max_gb(env["BLOOD_CACHE_DIR"], env)))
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
    cleanup_publish_locks(path)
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
    cleanup_publish_locks(path)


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
    elif command == "prune-cache":
        import argparse
        parser = argparse.ArgumentParser(prog="release_env.py prune-cache")
        parser.add_argument("--max-gb", type=float, default=None)
        parser.add_argument("--dry-run", action="store_true")
        parser.add_argument("--auto", action="store_true")
        parser.add_argument("--cache-dir", type=Path, default=None)
        parsed = parser.parse_args(rest)
        done = prune_blood_cache(
            parsed.cache_dir,
            max_gb=parsed.max_gb,
            dry_run=parsed.dry_run,
            auto=parsed.auto,
        )
        print(json.dumps(done))
        if done["failed"]:
            raise SystemExit(f"The compiler's cache was not trimmed: {done['failed']}")
    elif command == "venom":
        env = tool_environment(os.environ)
        run(env["VENOM_BIN"], rest, env)
    else:
        raise SystemExit("Expected verify, game, host, stack, prune-cache, venom or venom-web-threads")
