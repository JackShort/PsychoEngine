"""Shared infrastructure for the PsychoEngine 15-subsystem cross-engine benchmark suite.

Compares Rust (`origin/rust`) vs Venom (`origin/main`) across native CLI,
desktop player, and WebAssembly execution using identical inputs, cryptographic
output verification, ABBA alternating execution, and standardized statistics.
"""
from __future__ import annotations

from contextlib import contextmanager
from dataclasses import dataclass, field
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import stat
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from typing import Any, Callable, Dict, Iterable, Iterator, List, Optional, Sequence, Tuple

ROOT = Path(__file__).resolve().parents[2]
BENCH_ROOT = Path(__file__).resolve().parent
JS_DIR = BENCH_ROOT / "suites" / "js"
DEFAULT_RUST_HOME = (
    Path(tempfile.gettempdir()) / "pe-rust-main" if os.name == "nt" else Path("/tmp/pe-rust-main")
)

INVESTIGATE_THRESHOLD_PCT = 5.0
PRIORITY_THRESHOLD_PCT = 10.0


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_json(value: Any) -> str:
    encoded = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def sha256_file(path: Optional[Path]) -> Optional[str]:
    if path is None or not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def program_file(path: Path) -> Path:
    if os.name == "nt" and path.suffix.lower() != ".exe":
        full = path.with_name(path.name + ".exe")
        if not path.is_file() and full.is_file():
            return full
    return path


def safe_rmtree(path: Path, *, ignore_errors: bool = False) -> None:
    """Remove a directory tree cleanly, retrying transient Windows file locks."""
    if not path.exists():
        return

    def _clear_readonly(func: Any, target: str, _exc: Any) -> None:
        try:
            os.chmod(target, stat.S_IWRITE | stat.S_IREAD)
            func(target)
        except OSError:
            pass

    attempts = 5 if os.name == "nt" else 1
    for attempt in range(attempts):
        try:
            if sys.version_info >= (3, 12):
                shutil.rmtree(path, onexc=_clear_readonly)
            else:
                shutil.rmtree(path, onerror=_clear_readonly)
            return
        except OSError:
            if attempt + 1 >= attempts:
                if ignore_errors:
                    shutil.rmtree(path, ignore_errors=True)
                    return
                raise
            time.sleep(0.05 * (attempt + 1))


@contextmanager
def safe_tempdir(prefix: str = "pe-bench-") -> Iterator[str]:
    """Temporary directory context manager resilient to transient Windows file locks."""
    tmp = tempfile.mkdtemp(prefix=prefix)
    try:
        yield tmp
    finally:
        safe_rmtree(Path(tmp), ignore_errors=(os.name == "nt"))


def _browser_cache_roots() -> List[Path]:
    home = Path.home()
    roots: List[Path] = [ROOT / "target/browser-cache/v1"]
    if os.name == "nt":
        local_app = os.environ.get("LOCALAPPDATA")
        if local_app:
            roots.append(Path(local_app) / "PsychoEngine/browser/v1")
        roots.append(home / "AppData/Local/PsychoEngine/browser/v1")
    else:
        roots.append(home / "Library/Caches/PsychoEngine/browser/v1")
        xdg_cache = os.environ.get("XDG_CACHE_HOME")
        if xdg_cache:
            roots.append(Path(xdg_cache) / "PsychoEngine/browser/v1")
        roots.append(home / ".cache/PsychoEngine/browser/v1")
    return roots


def discover_node() -> Optional[Path]:
    """Locate Node.js using PATH and the same fallbacks as scripts/with-env."""
    found = shutil.which("node")
    if found:
        return Path(found)
    home = Path.home()
    candidates: List[Path] = []
    if os.name == "nt":
        for cache_root in _browser_cache_roots():
            if cache_root.is_dir():
                candidates.extend(sorted(cache_root.glob("node-*/node-*/node.exe"), reverse=True))
                candidates.extend(sorted(cache_root.glob("node-*/node.exe"), reverse=True))
        prog_files = Path(os.environ.get("ProgramFiles", r"C:\Program Files"))
        local_app = Path(os.environ.get("LOCALAPPDATA", str(home / "AppData/Local")))
        candidates.extend([
            prog_files / "nodejs/node.exe",
            local_app / "Programs/nodejs/node.exe",
            home / "scoop/apps/nodejs/current/node.exe",
            home / "scoop/apps/nodejs-lts/current/node.exe",
        ])
    else:
        candidates.extend([
            Path("/opt/homebrew/bin/node"),
            Path("/usr/local/bin/node"),
            home / ".cache/codex-runtimes/codex-primary-runtime/dependencies/node/bin/node",
        ])
        for cache_root in _browser_cache_roots():
            if cache_root.is_dir():
                candidates.extend(sorted(cache_root.glob("node-*/node-*/bin/node"), reverse=True))
    for path in candidates:
        if path.is_file() and (os.name == "nt" or os.access(path, os.X_OK)):
            return path
    return None


def discover_browser_env() -> Dict[str, str]:
    """Discover Playwright NODE_LIB/PSYCHOENGINE_PLAYWRIGHT and Chromium paths matching scripts/with-env."""
    extra: Dict[str, str] = {}
    home = Path.home()
    if (
        not os.environ.get("PSYCHOENGINE_PLAYWRIGHT")
        and not os.environ.get("NODE_LIB")
        and not (ROOT / "node_modules/playwright").is_dir()
    ):
        for cache_root in _browser_cache_roots():
            if cache_root.is_dir():
                pw_entries = sorted(cache_root.glob("playwright-*/package/index.mjs"), reverse=True)
                if pw_entries:
                    extra["PSYCHOENGINE_PLAYWRIGHT"] = str(pw_entries[0])
                    break
        if "PSYCHOENGINE_PLAYWRIGHT" not in extra:
            cached = home / ".cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules"
            if (cached / "playwright/index.mjs").is_file():
                extra["NODE_LIB"] = str(cached)
    if not os.environ.get("CHROMIUM"):
        if os.name == "nt":
            for cache_root in _browser_cache_roots():
                if cache_root.is_dir():
                    exes = sorted(cache_root.glob("chromium-*/chrome-win64/chrome.exe"), reverse=True)
                    if exes:
                        extra["CHROMIUM"] = str(exes[0])
                        break
        else:
            pw_cache = home / "Library/Caches/ms-playwright"
            if pw_cache.is_dir():
                apps = sorted(
                    pw_cache.glob(
                        "chromium-*/chrome-mac-*/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
                    ),
                    reverse=True,
                )
                for app in apps:
                    if app.is_file() and os.access(app, os.X_OK):
                        extra["CHROMIUM"] = str(app)
                        break
    if not os.environ.get("DEFAULT_GPU"):
        extra["DEFAULT_GPU"] = "0" if sys.platform.startswith("linux") else "1"
    return extra


def git_revision(repo: Optional[Path]) -> Dict[str, Optional[str]]:
    if repo is None or not repo.exists():
        return {"commit": None, "branch": None, "dirty": None}
    try:
        commit = subprocess.check_output(
            ["git", "-C", str(repo), "rev-parse", "HEAD"], text=True, stderr=subprocess.DEVNULL
        ).strip()
        branch = subprocess.check_output(
            ["git", "-C", str(repo), "rev-parse", "--abbrev-ref", "HEAD"],
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
        status = subprocess.check_output(
            ["git", "-C", str(repo), "status", "--porcelain"], text=True, stderr=subprocess.DEVNULL
        ).strip()
        return {"commit": commit, "branch": branch, "dirty": bool(status)}
    except Exception:
        return {"commit": None, "branch": None, "dirty": None}


def _win32_process_stats(handle: int) -> Tuple[int, float, float]:
    """Query Win32 PeakWorkingSetSize (bytes) and user/kernel CPU time (ms) from a process HANDLE."""
    if os.name != "nt" or not handle:
        return 0, 0.0, 0.0
    try:
        import ctypes
        import ctypes.wintypes as wt

        class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
            _fields_ = [
                ("cb", wt.DWORD),
                ("PageFaultCount", wt.DWORD),
                ("PeakWorkingSetSize", ctypes.c_size_t),
                ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
                ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t),
                ("PeakPagefileUsage", ctypes.c_size_t),
            ]

        k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        h_proc = ctypes.c_void_p(int(handle))

        pmc = PROCESS_MEMORY_COUNTERS()
        pmc.cb = ctypes.sizeof(PROCESS_MEMORY_COUNTERS)
        max_rss_bytes = 0
        get_mem = getattr(k32, "K32GetProcessMemoryInfo", None)
        if get_mem is None:
            psapi = ctypes.WinDLL("psapi", use_last_error=True)
            get_mem = psapi.GetProcessMemoryInfo
        if get_mem(h_proc, ctypes.byref(pmc), pmc.cb):
            max_rss_bytes = int(pmc.PeakWorkingSetSize)

        ct, et, kt, ut = wt.FILETIME(), wt.FILETIME(), wt.FILETIME(), wt.FILETIME()
        user_ms = 0.0
        sys_ms = 0.0
        if k32.GetProcessTimes(h_proc, ctypes.byref(ct), ctypes.byref(et), ctypes.byref(kt), ctypes.byref(ut)):
            user_ms = ((ut.dwHighDateTime << 32) | ut.dwLowDateTime) / 10000.0
            sys_ms = ((kt.dwHighDateTime << 32) | kt.dwLowDateTime) / 10000.0
        return max_rss_bytes, user_ms, sys_ms
    except Exception:
        return 0, 0.0, 0.0


def run_measured(
    cmd: Sequence[str],
    *,
    cwd: Path = ROOT,
    env: Optional[Dict[str, str]] = None,
    stdin_text: Optional[str] = None,
    timeout: float = 300.0,
) -> Dict[str, Any]:
    """Execute a subprocess and capture wall time (ms) and exact child max RSS (bytes)."""
    cmd_list = [str(c) for c in cmd]
    proc_env = os.environ.copy()
    if os.name == "nt":
        proc_env.setdefault("PYTHONUTF8", "1")
    if env:
        proc_env.update(env)

    # Use os.wait4 on POSIX to capture exact child peak RSS without modifying stdout/stderr.
    start = time.perf_counter()
    if hasattr(os, "wait4"):
        proc = subprocess.Popen(
            cmd_list,
            cwd=str(cwd),
            env=proc_env,
            stdin=subprocess.PIPE if stdin_text is not None else subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        out_chunks: List[bytes] = []
        err_chunks: List[bytes] = []

        def drain(stream: Any, sink: List[bytes]) -> None:
            try:
                while True:
                    block = stream.read(65536)
                    if not block:
                        break
                    sink.append(block)
            finally:
                try:
                    stream.close()
                except OSError:
                    pass

        t_out = threading.Thread(target=drain, args=(proc.stdout, out_chunks), daemon=True)
        t_err = threading.Thread(target=drain, args=(proc.stderr, err_chunks), daemon=True)
        t_out.start()
        t_err.start()

        if stdin_text is not None and proc.stdin is not None:
            try:
                proc.stdin.write(stdin_text.encode("utf-8"))
                proc.stdin.close()
            except BrokenPipeError:
                pass

        timed_out = False
        timer = None
        if timeout is not None and timeout > 0:
            def kill_on_timeout() -> None:
                nonlocal timed_out
                timed_out = True
                try:
                    proc.kill()
                except OSError:
                    pass

            timer = threading.Timer(timeout, kill_on_timeout)
            timer.daemon = True
            timer.start()

        try:
            _, status, rusage = os.wait4(proc.pid, 0)
        finally:
            if timer is not None:
                timer.cancel()

        wall_ms = (time.perf_counter() - start) * 1000.0
        t_out.join(timeout=5.0)
        t_err.join(timeout=5.0)

        if os.WIFEXITED(status):
            returncode = os.WEXITSTATUS(status)
        elif os.WIFSIGNALED(status):
            returncode = -os.WTERMSIG(status)
        else:
            returncode = 1
        proc.returncode = returncode

        rss_raw = int(getattr(rusage, "ru_maxrss", 0))
        # macOS reports ru_maxrss in bytes; Linux reports KiB.
        max_rss_bytes = rss_raw if sys.platform == "darwin" else rss_raw * 1024
        user_ms = float(getattr(rusage, "ru_utime", 0.0)) * 1000.0
        sys_ms = float(getattr(rusage, "ru_stime", 0.0)) * 1000.0
        stdout_text = b"".join(out_chunks).decode("utf-8", errors="replace")
        stderr_text = b"".join(err_chunks).decode("utf-8", errors="replace")
        if timed_out:
            raise subprocess.TimeoutExpired(cmd_list, timeout, output=stdout_text, stderr=stderr_text)
        return {
            "returncode": returncode,
            "stdout": stdout_text,
            "stderr": stderr_text,
            "wall_ms": wall_ms,
            "user_ms": user_ms,
            "sys_ms": sys_ms,
            "max_rss_bytes": max_rss_bytes,
        }

    # Windows (non-POSIX): keep Popen handle open across exit to query Win32 PeakWorkingSetSize & times.
    in_bytes = stdin_text.encode("utf-8") if stdin_text is not None else None
    with subprocess.Popen(
        cmd_list,
        cwd=str(cwd),
        env=proc_env,
        stdin=subprocess.PIPE if stdin_text is not None else subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as proc:
        try:
            out_bytes, err_bytes = proc.communicate(input=in_bytes, timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            out_bytes, err_bytes = proc.communicate()
            raise subprocess.TimeoutExpired(
                cmd_list,
                timeout,
                output=out_bytes.decode("utf-8", errors="replace"),
                stderr=err_bytes.decode("utf-8", errors="replace"),
            )
        wall_ms = (time.perf_counter() - start) * 1000.0
        handle = getattr(proc, "_handle", None)
        max_rss_bytes, user_ms, sys_ms = _win32_process_stats(int(handle) if handle is not None else 0)
        return {
            "returncode": int(proc.returncode if proc.returncode is not None else 1),
            "stdout": out_bytes.decode("utf-8", errors="replace"),
            "stderr": err_bytes.decode("utf-8", errors="replace"),
            "wall_ms": wall_ms,
            "user_ms": user_ms,
            "sys_ms": sys_ms,
            "max_rss_bytes": max_rss_bytes,
        }


@dataclass
class EngineConfig:
    label: str  # "rust" or "venom"
    home: Path
    engine: Path
    client: Path
    client_threaded: Path
    native_player: Path
    web_export: Optional[Path] = None

    @property
    def orders_filename(self) -> str:
        return "orders.psbc" if self.label == "rust" else "orders.venom"

    @property
    def is_rust(self) -> bool:
        return self.label == "rust"

    def availability(self) -> Dict[str, Any]:
        eng = program_file(self.engine)
        player = program_file(self.native_player)
        return {
            "label": self.label,
            "home": str(self.home),
            "home_exists": self.home.is_dir(),
            "engine": str(eng),
            "engine_ready": eng.is_file() and os.access(eng, os.X_OK),
            "client": str(self.client),
            "client_ready": (self.client / "player.js").is_file()
            and (self.client / "player_bg.wasm").is_file(),
            "client_threaded": str(self.client_threaded),
            "client_threaded_ready": (self.client_threaded / "player.js").is_file()
            and (self.client_threaded / "player_bg.wasm").is_file(),
            "native_player": str(player),
            "native_player_ready": player.is_file() and os.access(player, os.X_OK),
            "web_export": str(self.web_export) if self.web_export else None,
            "web_export_ready": bool(
                self.web_export and self.web_export.is_dir() and list(self.web_export.glob("app-*"))
            ),
        }

    def provenance(self) -> Dict[str, Any]:
        avail = self.availability()
        eng = program_file(self.engine)
        wasm = self.client / "player_bg.wasm"
        threaded_wasm = self.client_threaded / "player_bg.wasm"
        player = program_file(self.native_player)
        return {
            **avail,
            "git": git_revision(self.home),
            "engine_sha256": sha256_file(eng),
            "engine_bytes": eng.stat().st_size if eng.is_file() else None,
            "wasm_sha256": sha256_file(wasm),
            "wasm_bytes": wasm.stat().st_size if wasm.is_file() else None,
            "threaded_wasm_sha256": sha256_file(threaded_wasm),
            "threaded_wasm_bytes": threaded_wasm.stat().st_size if threaded_wasm.is_file() else None,
            "native_player_sha256": sha256_file(player),
        }


def _windows_venom_tool_env(home: Path, env: Dict[str, str]) -> None:
    """Populate Windows LLVM/Venom toolchain paths matching scripts/with-env."""
    if os.name != "nt":
        return
    path_parts = [p for p in env.get("PATH", "").split(os.pathsep) if p]

    def _prepend(directory: Path) -> None:
        if directory.is_dir():
            s = str(directory)
            if s not in path_parts:
                path_parts.insert(0, s)

    # Locate Venom toolchain from scripts/venom.pin if not already configured.
    pin = home / "scripts/venom.pin"
    if pin.is_file() and (not env.get("VENOM_BIN") or not env.get("BLOOD_STD_STORE")):
        for line in pin.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("name="):
                name = line[5:].strip()
                tc = Path.home() / ".blood/toolchains" / name
                if (tc / "venom.exe").is_file():
                    env.setdefault("VENOM_BIN", str(tc / "venom.exe"))
                    _prepend(tc)
                if (tc / "std-store").is_dir():
                    env.setdefault("BLOOD_STD_STORE", str(tc / "std-store"))
                break
    elif env.get("VENOM_BIN"):
        _prepend(Path(env["VENOM_BIN"]).parent)

    # Locate LLVM/clang (for compiled Venom game scripts such as destruction).
    if not shutil.which("clang", path=os.pathsep.join(path_parts)):
        tools_dir = home.parent / "PsychoEngine-tools"
        llvm_candidates: List[Path] = []
        if tools_dir.is_dir():
            llvm_candidates.extend(sorted(tools_dir.glob("llvm-*/bin"), reverse=True))
            llvm_candidates.append(tools_dir / "llvm/bin")
        llvm_candidates.extend([
            Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "LLVM/bin",
            Path.home() / "scoop/apps/llvm/current/bin",
        ])
        for cand in llvm_candidates:
            if (cand / "clang.exe").is_file():
                _prepend(cand)
                if (cand / "LLVM-C.dll").is_file():
                    env.setdefault("BLOOD_LLVM_DLL", str(cand / "LLVM-C.dll"))
                    env.setdefault("BLOOD_LIBLLVM", str(cand / "LLVM-C.dll"))
                break

    env["PATH"] = os.pathsep.join(path_parts)


class EngineClient:
    """Isolated CLI client matching scripts/author.py with wall-time and RSS telemetry."""

    def __init__(
        self,
        engine_cfg: EngineConfig,
        state_dir: Path,
        *,
        extra_env: Optional[Dict[str, str]] = None,
        timeout: float = 300.0,
    ) -> None:
        self.cfg = engine_cfg
        self.binary = program_file(engine_cfg.engine.resolve())
        self.state_dir = state_dir
        self.timeout = timeout
        self.session: Optional[str] = None
        self.env = os.environ.copy()
        self.env["ENGINE_STATE"] = str(state_dir)
        self.env["ENGINE_HOME"] = str(engine_cfg.home.resolve())
        self.env["ENGINE_RESIDENT"] = "0"
        self.env.pop("ENGINE_SOCKET", None)
        if os.name == "nt":
            self.env.setdefault("PYTHONUTF8", "1")
            self.env.setdefault("WGPU_BACKEND", "dx12")
            # Ensure Windows finds DXC (dxcompiler.dll/dxil.dll), SDL3.dll and OpenSSL for each engine.
            path_parts = [p for p in self.env.get("PATH", "").split(os.pathsep) if p]
            for extra_dir in (
                engine_cfg.native_player.resolve().parent,
                self.binary.parent,
                engine_cfg.home.resolve() / "ffi/sdl3/vendor/windows-x64/lib",
                engine_cfg.home.resolve() / "ffi/net-tls/vendor/windows-x64/lib",
            ):
                if extra_dir.is_dir():
                    s_dir = str(extra_dir)
                    if s_dir not in path_parts:
                        path_parts.insert(0, s_dir)
            self.env["PATH"] = os.pathsep.join(path_parts)
            if not engine_cfg.is_rust:
                _windows_venom_tool_env(engine_cfg.home.resolve(), self.env)
        if extra_env:
            self.env.update(extra_env)
        self.max_rss_bytes: int = 0
        self.call_history: List[Dict[str, Any]] = []

    def call_timed(self, operation: str, timeout: Optional[float] = None, **arguments: Any) -> Tuple[Dict[str, Any], Dict[str, Any]]:
        if self.session and "session" not in arguments and operation != "doctor":
            arguments["session"] = self.session
        no_args = operation == "doctor" and not arguments
        if not no_args:
            # Benchmarks change scenes beside the code, as the hand in Studio does
            arguments.setdefault("byHand", True)
        data = "" if no_args else json.dumps(arguments, separators=(",", ":"))
        long_args = len(data) > 16000
        if no_args:
            cmd = [str(self.binary), operation]
        else:
            cmd = [str(self.binary), operation, *(["--args", "-"] if long_args else [data])]
        res = run_measured(
            cmd,
            cwd=self.cfg.home.resolve() if self.cfg.home.is_dir() else ROOT,
            env=self.env,
            stdin_text=data if long_args else None,
            timeout=timeout or self.timeout,
        )
        self.max_rss_bytes = max(self.max_rss_bytes, res["max_rss_bytes"])
        meta = {
            "op": operation,
            "wall_ms": res["wall_ms"],
            "user_ms": res["user_ms"],
            "sys_ms": res["sys_ms"],
            "max_rss_bytes": res["max_rss_bytes"],
            "input_bytes": len(data.encode("utf-8")),
            "output_bytes": len(res["stdout"].encode("utf-8")),
        }
        self.call_history.append(meta)
        if res["returncode"] != 0:
            detail = res["stdout"]
            try:
                err = json.loads(detail)
                if isinstance(err, dict):
                    err.pop("context", None)
                    detail = json.dumps(err)
            except Exception:
                pass
            raise RuntimeError(
                f"[{self.cfg.label}] {operation} failed (rc={res['returncode']}):\n"
                f"{detail[:1800]}\n{res['stderr'][:600]}"
            )
        return json.loads(res["stdout"]), meta

    def __call__(self, operation: str, timeout: Optional[float] = None, **arguments: Any) -> Dict[str, Any]:
        payload, _ = self.call_timed(operation, timeout=timeout, **arguments)
        return payload

    def await_build(self, job: Dict[str, Any], timeout: float = 600.0) -> Tuple[Dict[str, Any], float]:
        t0 = time.perf_counter()
        stop = time.monotonic() + timeout
        while job.get("state") in {"queued", "running", "interrupted"}:
            ms = int((stop - time.monotonic()) * 1000)
            if ms < 1:
                raise TimeoutError(f"Build job {job.get('id')} timed out")
            job = self("job.wait", job=job["id"], timeoutMs=min(ms, 120000))
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        if job.get("state") != "succeeded":
            raise RuntimeError(f"[{self.cfg.label}] build failed: {json.dumps(job)[:1800]}")
        return job, elapsed_ms


def ground_code(spec: Dict[str, Any]) -> str:
    """Scene code that sculpts the ground of this plan. `terrain.build` cooks the ground that the code has."""

    def data(value: Dict[str, Any]) -> str:
        return 'fields().with(r##"' + json.dumps(value, separators=(",", ":")) + '"##)'

    def numbers(values: Sequence[float]) -> str:
        return "[" + ", ".join(repr(float(v)) for v in values) + "]"

    bounds = spec["bounds"]
    steps = "\n        ".join(
        f'sculpt("{step["kind"]}", {data({k: v for k, v in step.items() if k != "kind"})})' for step in spec["modifiers"]
    )
    return f"""pub fn scene() needs {{ Scene }} {{
    terrain(land("void", water: "dry"))
    sculpted("{spec["id"]}", {numbers(bounds["min"])}, {numbers(bounds["max"])}, [
        {steps}
    ], seed: {float(spec["seed"])}, low: {float(bounds["minY"])}, high: {float(bounds["maxY"])}, piece: {float(spec["partitionSize"])},
        detail: "{spec["resolution"]}", materials: [{", ".join(map(data, spec["materials"]))}],
        areas: [{", ".join(map(data, spec.get("regions", [])))}])
}}
"""


@dataclass
class BenchContext:
    out_dir: Path
    cache_dir: Path
    engines: Dict[str, EngineConfig]
    only: str = "both"  # "both", "venom", "rust"
    repeats: int = 2
    quick: bool = False
    dry_run: bool = False
    browser: bool = False
    channel_tolerance: int = 0
    node_bin: Optional[Path] = None
    browser_env: Dict[str, str] = field(default_factory=dict)
    _blank_exports: Dict[str, Path] = field(default_factory=dict)

    def active_labels(self) -> List[str]:
        if self.only == "venom":
            return ["venom"]
        if self.only == "rust":
            return ["rust"]
        return ["rust", "venom"]

    def abba_order(self) -> List[Tuple[int, str]]:
        """Generate alternating execution schedule.

        In dual-engine mode: each repeat is a full ABBA block (`V, R, R, V`,
        then `R, V, V, R` on alternating blocks) to cancel thermal and cache drift.
        In single-engine mode: runs `max(2, repeats)` independent samples when
        not quick (or `max(2, repeats)` so p50/p95/spread are always defined).
        """
        if self.only != "both":
            n = max(2, self.repeats) if not self.quick else max(1, self.repeats)
            return [(i, self.only) for i in range(n)]
        seq: List[Tuple[int, str]] = []
        idx = 0
        for block in range(max(1, self.repeats)):
            order = ("venom", "rust", "rust", "venom") if block % 2 == 0 else ("rust", "venom", "venom", "rust")
            for label in order:
                seq.append((idx, label))
                idx += 1
        return seq

    def node_env(self) -> Dict[str, str]:
        env = os.environ.copy()
        env.update(self.browser_env)
        if self.node_bin is not None:
            node_dir = str(self.node_bin.parent)
            path_now = env.get("PATH", "")
            if node_dir not in path_now.split(os.pathsep):
                env["PATH"] = f"{node_dir}{os.pathsep}{path_now}" if path_now else node_dir
        return env

    def run_node(
        self,
        script: Path,
        args: Sequence[Any],
        *,
        cwd: Path = ROOT,
        env_extra: Optional[Dict[str, str]] = None,
        timeout: float = 300.0,
    ) -> Tuple[Dict[str, Any], Dict[str, Any]]:
        if self.node_bin is None:
            raise RuntimeError("Node.js not found. Run via ./scripts/with-env or install Node.js.")
        env = self.node_env()
        if env_extra:
            env.update(env_extra)
        res = run_measured([str(self.node_bin), str(script), *[str(a) for a in args]], cwd=cwd, env=env, timeout=timeout)
        if res["returncode"] != 0:
            raise RuntimeError(
                f"node {script.name} failed (rc={res['returncode']}):\n"
                f"STDOUT: {res['stdout'][-1200:]}\nSTDERR: {res['stderr'][-2000:]}"
            )
        lines = [line.strip() for line in res["stdout"].splitlines() if line.strip()]
        if not lines:
            raise RuntimeError(f"node {script.name} produced empty stdout")
        payload = json.loads(lines[-1])
        return payload, res

    def ensure_blank_app(self, cfg: EngineConfig) -> Optional[Path]:
        """Return an exported app-* dir (for valid orders.psbc / orders.venom) if needed.

        If cfg.web_export is provided, use it directly. Otherwise, if cfg.engine
        is available, cache a minimal blank export under cache_dir. If neither
        is available, return cfg.client when player.js + player_bg.wasm exist.
        """
        if cfg.label in self._blank_exports:
            return self._blank_exports[cfg.label]
        if cfg.web_export and cfg.web_export.is_dir():
            apps = sorted(cfg.web_export.glob("app-*"))
            if apps:
                self._blank_exports[cfg.label] = apps[0]
                return apps[0]
            if (cfg.web_export / "player_bg.wasm").is_file():
                self._blank_exports[cfg.label] = cfg.web_export
                return cfg.web_export
        # For Venom, raw target/client works with empty orders (new Uint8Array()).
        # For Rust, if an engine binary is ready, export a tiny blank project once
        # so orders.psbc exists for Wasm Game construction.
        avail = cfg.availability()
        if cfg.is_rust and avail["engine_ready"] and avail["client_ready"]:
            export_root = self.cache_dir / f"blank-export-{cfg.label}"
            dist_web = export_root / "project/dist/web"
            apps = sorted(dist_web.glob("app-*")) if dist_web.is_dir() else []
            if not apps:
                if export_root.exists():
                    safe_rmtree(export_root)
                export_root.mkdir(parents=True, exist_ok=True)
                client = EngineClient(cfg, export_root / "state")
                project = export_root / "project"
                client("project.create", path=str(project), id="bench_blank", template="blank", requestKey="new")
                opened = client("session.open", project=str(project), requestKey="open")
                client.session = opened["session"]
                job, _ = client.await_build(
                    client("build.create", revision=opened["revision"], requestKey="build")
                )
                client("export.web", build=job["build"], path="dist/web", requestKey="web")
                apps = sorted(dist_web.glob("app-*"))
            if apps:
                self._blank_exports[cfg.label] = apps[0]
                return apps[0]
        if avail["client_ready"]:
            self._blank_exports[cfg.label] = cfg.client.resolve()
            return cfg.client.resolve()
        return None


def percentile(sorted_vals: Sequence[float], q: float) -> Optional[float]:
    if not sorted_vals:
        return None
    n = len(sorted_vals)
    idx = min(n - 1, max(0, math.ceil(q * n) - 1))
    return float(sorted_vals[idx])


def summarize_series(values: Iterable[Optional[float]]) -> Dict[str, Any]:
    clean = sorted(float(v) for v in values if v is not None and math.isfinite(float(v)))
    if not clean:
        return {
            "n": 0,
            "min": None,
            "p25": None,
            "p50": None,
            "mean": None,
            "p95": None,
            "p99": None,
            "max": None,
            "iqr": None,
            "mad": None,
            "spread": None,
            "spread_pct": None,
            "cv_pct": None,
        }
    med = float(statistics.median(clean))
    mean_v = float(statistics.mean(clean))
    p25 = percentile(clean, 0.25)
    p75 = percentile(clean, 0.75)
    p95 = percentile(clean, 0.95)
    p99 = percentile(clean, 0.99)
    iqr = (p75 - p25) if (p75 is not None and p25 is not None) else 0.0
    mad = float(statistics.median(abs(x - med) for x in clean))
    spread = clean[-1] - clean[0]
    spread_pct = (spread / med * 100.0) if med > 0 else 0.0
    sd = float(statistics.pstdev(clean)) if len(clean) > 1 else 0.0
    cv_pct = (sd / mean_v * 100.0) if mean_v > 0 else 0.0
    return {
        "n": len(clean),
        "min": clean[0],
        "p25": p25,
        "p50": med,
        "mean": mean_v,
        "p95": p95,
        "p99": p99,
        "max": clean[-1],
        "iqr": iqr,
        "mad": mad,
        "spread": spread,
        "spread_pct": spread_pct,
        "cv_pct": cv_pct,
    }


def classify_delta(
    rust_val: Optional[float],
    venom_val: Optional[float],
    *,
    parity_ok: bool,
    lower_is_better: bool = True,
) -> Dict[str, Any]:
    """Compute signed delta % (positive = Venom regression) and charter status flag."""
    if not parity_ok:
        return {"delta_pct": None, "status": "PARITY_FAIL", "regression_flag": "PARITY_FAIL"}
    if rust_val is None and venom_val is not None:
        return {"delta_pct": None, "status": "VENOM_ONLY", "regression_flag": "NONE"}
    if venom_val is None and rust_val is not None:
        return {"delta_pct": None, "status": "RUST_ONLY", "regression_flag": "NONE"}
    if rust_val is None or venom_val is None:
        return {"delta_pct": None, "status": "UNAVAILABLE", "regression_flag": "NONE"}
    if rust_val == 0:
        delta_pct = 0.0 if venom_val == 0 else (100.0 if lower_is_better else -100.0)
    else:
        raw = ((venom_val - rust_val) / abs(rust_val)) * 100.0
        delta_pct = raw if lower_is_better else -raw
    if delta_pct > PRIORITY_THRESHOLD_PCT:
        status = "PRIORITY >10%"
        flag = "PRIORITY"
    elif delta_pct > INVESTIGATE_THRESHOLD_PCT:
        status = "INVESTIGATE >5%"
        flag = "INVESTIGATE"
    else:
        status = "PASS"
        flag = "PASS"
    return {"delta_pct": delta_pct, "status": status, "regression_flag": flag}


@dataclass
class SampleResult:
    engine: str
    sample_index: int
    primary_value: float
    primary_unit: str
    metrics: Dict[str, float]
    digests: Dict[str, str]
    memory_bytes: Dict[str, Optional[int]] = field(default_factory=dict)
    bytes_copied: Optional[int] = None
    notes: Dict[str, Any] = field(default_factory=dict)
    engine_specific_digests: Dict[str, str] = field(default_factory=dict)

    def to_dict(self) -> Dict[str, Any]:
        return {
            "engine": self.engine,
            "sample_index": self.sample_index,
            "primary_value": self.primary_value,
            "primary_unit": self.primary_unit,
            "metrics": self.metrics,
            "digests": self.digests,
            "engine_specific_digests": self.engine_specific_digests,
            "memory_bytes": self.memory_bytes,
            "bytes_copied": self.bytes_copied,
            "notes": self.notes,
        }


@dataclass
class SubsystemSpec:
    index: int
    key: str
    name: str
    primary_metric: str
    primary_unit: str
    lower_is_better: bool
    surfaces: List[str]
    reuses: List[str]
    description: str
    check_prereqs: Callable[[BenchContext, EngineConfig], Tuple[bool, str]]
    run_sample: Callable[[BenchContext, EngineConfig, int], SampleResult]
    root_cause_hint: str = ""


def verify_digests(samples: List[SampleResult]) -> Dict[str, Any]:
    """Verify deterministic output parity within each engine and across Rust vs Venom."""
    by_engine: Dict[str, List[SampleResult]] = {}
    for s in samples:
        by_engine.setdefault(s.engine, []).append(s)

    mismatches: List[str] = []
    canonical: Dict[str, Dict[str, str]] = {}

    for eng, group in by_engine.items():
        ref = group[0].digests
        canonical[eng] = dict(ref)
        for other in group[1:]:
            if other.digests != ref:
                keys = sorted(set(ref) | set(other.digests))
                for k in keys:
                    if ref.get(k) != other.digests.get(k):
                        mismatches.append(
                            f"within-{eng} non-determinism on '{k}': "
                            f"sample {group[0].sample_index}={ref.get(k)} vs sample {other.sample_index}={other.digests.get(k)}"
                        )

    if "rust" in canonical and "venom" in canonical:
        r_dig, v_dig = canonical["rust"], canonical["venom"]
        for k in sorted(set(r_dig) | set(v_dig)):
            if r_dig.get(k) != v_dig.get(k):
                mismatches.append(
                    f"cross-engine parity mismatch on '{k}': rust={r_dig.get(k)} vs venom={v_dig.get(k)}"
                )

    return {
        "ok": len(mismatches) == 0,
        "mismatches": mismatches,
        "digests": canonical,
    }


def execute_subsystem(ctx: BenchContext, spec: SubsystemSpec) -> Dict[str, Any]:
    """Run a subsystem benchmark across active engines in ABBA alternating order."""
    active = ctx.active_labels()
    prereqs: Dict[str, Dict[str, Any]] = {}
    for label in active:
        ok, reason = spec.check_prereqs(ctx, ctx.engines[label])
        prereqs[label] = {"ready": ok, "reason": reason}

    if ctx.dry_run:
        all_ready = all(p["ready"] for p in prereqs.values())
        return {
            "index": spec.index,
            "key": spec.key,
            "name": spec.name,
            "primary_metric": spec.primary_metric,
            "primary_unit": spec.primary_unit,
            "lower_is_better": spec.lower_is_better,
            "surfaces": spec.surfaces,
            "reuses": spec.reuses,
            "description": spec.description,
            "prereqs": prereqs,
            "status": "DRY_RUN_READY" if all_ready else "DRY_RUN_BLOCKED",
            "regression_flag": "NONE",
            "parity": {"ok": True, "mismatches": [], "digests": {}},
            "schedule": [label for _, label in ctx.abba_order()],
            "engines": {},
            "samples": [],
            "root_cause": "; ".join(
                f"{k}: {v['reason']}" for k, v in prereqs.items() if not v["ready"]
            )
            or "dry-run only",
        }

    missing = [f"{k} ({v['reason']})" for k, v in prereqs.items() if not v["ready"]]
    if missing:
        return {
            "index": spec.index,
            "key": spec.key,
            "name": spec.name,
            "primary_metric": spec.primary_metric,
            "primary_unit": spec.primary_unit,
            "lower_is_better": spec.lower_is_better,
            "surfaces": spec.surfaces,
            "reuses": spec.reuses,
            "description": spec.description,
            "prereqs": prereqs,
            "status": "UNAVAILABLE",
            "regression_flag": "NONE",
            "parity": {"ok": True, "mismatches": [], "digests": {}},
            "schedule": [],
            "engines": {},
            "samples": [],
            "root_cause": "Missing prerequisites: " + "; ".join(missing),
        }

    schedule = ctx.abba_order()
    samples: List[SampleResult] = []
    error_detail: Optional[str] = None
    t0 = time.perf_counter()
    for sample_idx, label in schedule:
        try:
            result = spec.run_sample(ctx, ctx.engines[label], sample_idx)
            samples.append(result)
        except Exception as exc:
            error_detail = f"{label}[{sample_idx}]: {exc}"
            break
    elapsed_s = time.perf_counter() - t0

    if error_detail is not None:
        return {
            "index": spec.index,
            "key": spec.key,
            "name": spec.name,
            "primary_metric": spec.primary_metric,
            "primary_unit": spec.primary_unit,
            "lower_is_better": spec.lower_is_better,
            "surfaces": spec.surfaces,
            "reuses": spec.reuses,
            "description": spec.description,
            "prereqs": prereqs,
            "status": "ERROR",
            "regression_flag": "ERROR",
            "parity": {"ok": False, "mismatches": [error_detail], "digests": {}},
            "schedule": [label for _, label in schedule],
            "elapsed_seconds": round(elapsed_s, 3),
            "engines": {},
            "samples": [s.to_dict() for s in samples],
            "root_cause": error_detail,
        }

    parity = verify_digests(samples)
    per_engine: Dict[str, Any] = {}
    for label in active:
        group = [s for s in samples if s.engine == label]
        metric_keys = sorted(set().union(*(s.metrics.keys() for s in group)))
        mem_keys = sorted(set().union(*(s.memory_bytes.keys() for s in group)))
        per_engine[label] = {
            "primary": summarize_series(s.primary_value for s in group),
            "metrics": {k: summarize_series(s.metrics.get(k) for s in group) for k in metric_keys},
            "memory_bytes": {
                k: summarize_series(s.memory_bytes.get(k) for s in group) for k in mem_keys
            },
            "bytes_copied": summarize_series(s.bytes_copied for s in group),
            "digests": group[0].digests if group else {},
            "engine_specific_digests": group[0].engine_specific_digests if group else {},
        }

    rust_p50 = per_engine.get("rust", {}).get("primary", {}).get("p50")
    venom_p50 = per_engine.get("venom", {}).get("primary", {}).get("p50")
    classification = classify_delta(
        rust_p50,
        venom_p50,
        parity_ok=parity["ok"],
        lower_is_better=spec.lower_is_better,
    )

    if not parity["ok"]:
        root_cause = "; ".join(parity["mismatches"][:3])
    elif classification["status"] in ("INVESTIGATE >5%", "PRIORITY >10%"):
        root_cause = spec.root_cause_hint or "Pending profile attribution"
    elif classification["status"] == "VENOM_ONLY":
        root_cause = "Single-engine Venom baseline (Rust baseline not run)"
    elif classification["status"] == "RUST_ONLY":
        root_cause = "Single-engine Rust baseline (Venom baseline not run)"
    else:
        root_cause = "Within 5% parity target"

    return {
        "index": spec.index,
        "key": spec.key,
        "name": spec.name,
        "primary_metric": spec.primary_metric,
        "primary_unit": spec.primary_unit,
        "lower_is_better": spec.lower_is_better,
        "surfaces": spec.surfaces,
        "reuses": spec.reuses,
        "description": spec.description,
        "prereqs": prereqs,
        "status": classification["status"],
        "regression_flag": classification["regression_flag"],
        "delta_pct": classification["delta_pct"],
        "parity": parity,
        "schedule": [label for _, label in schedule],
        "elapsed_seconds": round(elapsed_s, 3),
        "engines": per_engine,
        "samples": [s.to_dict() for s in samples],
        "root_cause": root_cause,
    }


def _fmt_val(val: Optional[float], unit: str) -> str:
    if val is None:
        return "—"
    if abs(val) >= 100.0:
        return f"{val:.1f} {unit}"
    if abs(val) >= 1.0:
        return f"{val:.2f} {unit}"
    return f"{val:.3f} {unit}"


def _fmt_mib(val: Optional[float]) -> str:
    if val is None or val <= 0:
        return "—"
    return f"{val / (1024.0 * 1024.0):.1f} MiB"


def _fmt_bytes(val: Optional[float]) -> str:
    if val is None or val <= 0:
        return "—"
    if val >= 1024 * 1024:
        return f"{val / (1024.0 * 1024.0):.2f} MiB"
    if val >= 1024:
        return f"{val / 1024.0:.1f} KiB"
    return f"{int(val)} B"


def _best_memory(engine_block: Dict[str, Any]) -> Optional[float]:
    mem = engine_block.get("memory_bytes") or {}
    for preferred in ("wasm_peak", "wasm_final", "native_rss_max", "gpu_estimate", "wasm_opened"):
        if preferred in mem and mem[preferred].get("p50"):
            return mem[preferred]["p50"]
    for stats in mem.values():
        if stats.get("p50"):
            return stats["p50"]
    return None


def build_report(ctx: BenchContext, results: List[Dict[str, Any]]) -> Dict[str, Any]:
    counts: Dict[str, int] = {}
    for row in results:
        st = row["status"]
        counts[st] = counts.get(st, 0) + 1
    return {
        "schema": 1,
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "charter": {
            "subsystems_total": 15,
            "investigate_threshold_pct": INVESTIGATE_THRESHOLD_PCT,
            "priority_threshold_pct": PRIORITY_THRESHOLD_PCT,
            "schedule_policy": "ABBA alternating (V, R, R, V / R, V, V, R)",
            "parity_gate": "Identical deterministic digests required before accepting timings",
        },
        "config": {
            "only": ctx.only,
            "repeats": ctx.repeats,
            "quick": ctx.quick,
            "dry_run": ctx.dry_run,
            "browser": ctx.browser,
            "channel_tolerance": ctx.channel_tolerance,
        },
        "host": {
            "platform": platform.platform(),
            "machine": platform.machine(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
            "node": str(ctx.node_bin) if ctx.node_bin else None,
        },
        "provenance": {label: cfg.provenance() for label, cfg in ctx.engines.items()},
        "summary_counts": counts,
        "subsystems": results,
    }


def render_markdown(report: Dict[str, Any]) -> str:
    lines: List[str] = [
        "# PsychoEngine 15-Subsystem Performance Parity Report",
        "",
        f"Generated: `{report['generated_utc']}`  ",
        f"Host: `{report['host']['platform']}` ({report['host']['cpu_count']} CPUs, Python `{report['host']['python']}`)  ",
        f"Mode: `only={report['config']['only']}`, `repeats={report['config']['repeats']}`, "
        f"`quick={report['config']['quick']}`, `dry_run={report['config']['dry_run']}`",
        "",
        "## Executive Parity Summary",
        "",
        "| Subsystem | Rust | Venom | Difference | Root cause | Status |",
        "| --- | ---: | ---: | ---: | --- | --- |",
    ]
    for row in report["subsystems"]:
        unit = row["primary_unit"]
        r_p50 = row.get("engines", {}).get("rust", {}).get("primary", {}).get("p50")
        v_p50 = row.get("engines", {}).get("venom", {}).get("primary", {}).get("p50")
        delta = row.get("delta_pct")
        delta_str = f"{delta:+.2f}%" if delta is not None else "—"
        label = f"{row['index']:02d}. {row['name']} (`{row['primary_metric']}`)"
        root_cause = (row.get("root_cause") or "—").replace("|", "/").replace("\n", " ")
        lines.append(
            f"| {label} | {_fmt_val(r_p50, unit)} | {_fmt_val(v_p50, unit)} | "
            f"{delta_str} | {root_cause} | `{row['status']}` |"
        )

    lines.extend([
        "",
        "## Distribution, Memory, Bytes Copied & Digest Parity",
        "",
        "| Subsystem | Engine | p50 | p95 | Spread (min–max) | Memory (peak) | Bytes Copied | Parity |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |",
    ])
    for row in report["subsystems"]:
        unit = row["primary_unit"]
        parity_str = "PASS" if row.get("parity", {}).get("ok") else "FAIL"
        engines = row.get("engines") or {}
        if not engines:
            lines.append(f"| {row['index']:02d}. {row['name']} | — | — | — | — | — | — | {row['status']} |")
            continue
        for eng_label, block in engines.items():
            p = block.get("primary") or {}
            spread_s = (
                f"{_fmt_val(p.get('min'), unit)}–{_fmt_val(p.get('max'), unit)}"
                if p.get("min") is not None
                else "—"
            )
            mem_s = _fmt_mib(_best_memory(block))
            copied_s = _fmt_bytes((block.get("bytes_copied") or {}).get("p50"))
            lines.append(
                f"| {row['index']:02d}. {row['name']} | `{eng_label}` | "
                f"{_fmt_val(p.get('p50'), unit)} | {_fmt_val(p.get('p95'), unit)} | "
                f"{spread_s} | {mem_s} | {copied_s} | `{parity_str}` |"
            )

    lines.extend([
        "",
        "## Artifact Provenance",
        "",
        "| Engine | Branch / Commit | Engine Binary | Wasm Size | Ready |",
        "| --- | --- | --- | ---: | --- |",
    ])
    for label, prov in report["provenance"].items():
        git = prov.get("git") or {}
        rev = f"{git.get('branch') or '?'}@{(git.get('commit') or '?')[:10]}"
        eng_sha = (prov.get("engine_sha256") or "missing")[:12]
        wasm_sz = _fmt_mib(prov.get("wasm_bytes"))
        ready = f"cli={'yes' if prov.get('engine_ready') else 'no'}, wasm={'yes' if prov.get('client_ready') else 'no'}, threaded={'yes' if prov.get('client_threaded_ready') else 'no'}"
        lines.append(f"| `{label}` | `{rev}` | `{eng_sha}` | {wasm_sz} | {ready} |")

    lines.extend([
        "",
        "## Thresholds & Methodology",
        "",
        "- **Alternating ABBA schedule:** Dual-engine runs execute in `V, R, R, V` / `R, V, V, R` blocks to cancel thermal and cache drift.",
        "- **Strict output parity gate:** Deterministic output digests (simulation digest, ledger SHA-256, audio PCM hash, tile/texture SHA-256, pixel comparison) must agree before timings are accepted.",
        f"- **Regression flags:** `PASS` (≤ +{INVESTIGATE_THRESHOLD_PCT:.0f}%), `INVESTIGATE >5%` (+{INVESTIGATE_THRESHOLD_PCT:.0f}% to +{PRIORITY_THRESHOLD_PCT:.0f}%), `PRIORITY >10%` (> +{PRIORITY_THRESHOLD_PCT:.0f}%), `PARITY_FAIL` (digest mismatch).",
        "",
    ])
    return "\n".join(lines)


def write_reports(out_dir: Path, report: Dict[str, Any]) -> Tuple[Path, Path]:
    out_dir.mkdir(parents=True, exist_ok=True)
    json_path = out_dir / "report.json"
    md_path = out_dir / "report.md"
    json_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    md_path.write_text(render_markdown(report), encoding="utf-8")
    return json_path, md_path


def make_default_engines(
    *,
    rust_home: Path = DEFAULT_RUST_HOME,
    rust_engine: Optional[Path] = None,
    venom_home: Path = ROOT,
    venom_engine: Optional[Path] = None,
    rust_client: Optional[Path] = None,
    venom_client: Optional[Path] = None,
    rust_client_threaded: Optional[Path] = None,
    venom_client_threaded: Optional[Path] = None,
    rust_native_player: Optional[Path] = None,
    venom_native_player: Optional[Path] = None,
    rust_web: Optional[Path] = None,
    venom_web: Optional[Path] = None,
) -> Dict[str, EngineConfig]:
    r_home = rust_home.resolve()
    v_home = venom_home.resolve()
    return {
        "rust": EngineConfig(
            label="rust",
            home=r_home,
            engine=(rust_engine or (r_home / "target/release/engine")).resolve(),
            client=(rust_client or (r_home / "target/client")).resolve(),
            client_threaded=(rust_client_threaded or (r_home / "target/client-threaded")).resolve(),
            native_player=(rust_native_player or (r_home / "target/native/psychoengine-player")).resolve(),
            web_export=rust_web.resolve() if rust_web else None,
        ),
        "venom": EngineConfig(
            label="venom",
            home=v_home,
            engine=(venom_engine or (v_home / "target/release/engine")).resolve(),
            client=(venom_client or (v_home / "target/client")).resolve(),
            client_threaded=(venom_client_threaded or (v_home / "target/client-threaded")).resolve(),
            native_player=(venom_native_player or (v_home / "target/native/psychoengine-player")).resolve(),
            web_export=venom_web.resolve() if venom_web else None,
        ),
    }


def run_standalone_suite(spec: SubsystemSpec) -> None:
    """Standard CLI entrypoint so any suite module can be run directly."""
    import argparse

    parser = argparse.ArgumentParser(description=f"Subsystem {spec.index:02d}: {spec.name} — {spec.description}")
    parser.add_argument("--rust-home", type=Path, default=DEFAULT_RUST_HOME)
    parser.add_argument("--rust-engine", type=Path)
    parser.add_argument("--venom-engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--rust-client", type=Path)
    parser.add_argument("--venom-client", type=Path, default=ROOT / "target/client")
    parser.add_argument("--rust-client-threaded", type=Path)
    parser.add_argument("--venom-client-threaded", type=Path, default=ROOT / "target/client-threaded")
    parser.add_argument("--rust-web", type=Path)
    parser.add_argument("--venom-web", type=Path)
    parser.add_argument("--only", choices=["both", "venom", "rust"], default="both")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--quick", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--out", type=Path, default=ROOT / "target/bench-report" / spec.key)
    args = parser.parse_args()

    engines = make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        venom_engine=args.venom_engine,
        rust_client=args.rust_client,
        venom_client=args.venom_client,
        rust_client_threaded=args.rust_client_threaded,
        venom_client_threaded=args.venom_client_threaded,
        rust_web=args.rust_web,
        venom_web=args.venom_web,
    )
    out_dir = args.out.resolve()
    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=out_dir / "_cache",
        engines=engines,
        only=args.only,
        repeats=args.repeats,
        quick=args.quick,
        dry_run=args.dry_run,
        browser=args.browser,
        node_bin=discover_node(),
        browser_env=discover_browser_env(),
    )
    result = execute_subsystem(ctx, spec)
    report = build_report(ctx, [result])
    json_path, md_path = write_reports(out_dir, report)
    print(render_markdown(report))
    print(f"Wrote {json_path} and {md_path}")
    if result["status"] in ("ERROR", "PARITY_FAIL"):
        sys.exit(1)
