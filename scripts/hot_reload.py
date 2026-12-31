#!/usr/bin/env python3
"""Hot-reload dev host builder, single-def patch publisher, and live file watcher for PsychoEngine.

Uses Venom's `--dev --hot-swap` resident host (`RtMode.HostExport`, `BLOOD_DEV_CC=libllvm`,
`--fp-strict`, `--lto off`) paired with `--emit patch-dylib --patch-def <FQN>` single-definition
incremental patches loaded live via `pe_script.HotPatchSession` (`std.hot_swap`).

Compiler state is isolated in `--slot hot` (or `--db` / `PE_HOT_DB`) so stock `player`, `main`,
and `test` build slots remain completely untouched while sharing `$BLOOD_CACHE_DIR/objs`.

Subcommands:
  build     Build (or reuse) the resident `--dev --hot-swap` host binary.
  patch     Compile one `@hot_swappable` definition into a patch `.dylib`/`.so` and publish it.
  rollback  Atomically roll back the most recent live patch in the running host.
  slots     Query `@hot_swappable` dispatch slots registered in the host binary.
  status    Print the latest `<hot_dir>/status.json` receipt written by the running host.
  watch     Build host, launch it with `PE_HOT_RELOAD_DIR`, and live-patch edited files on save.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
from typing import Any

sys.dont_write_bytecode = True

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import release_env  # noqa: E402

DEFAULT_ENTRY = "pe_player_desktop.main"
DEFAULT_PATCH_ENTRY = "pe_player_desktop.hot_reload_patch_anchor"
DEFAULT_SLOT = "hot"
DEFAULT_HOST_DIR = ROOT / "target/hot"
DEFAULT_HOST_BIN = DEFAULT_HOST_DIR / "psychoengine-player-hot"
DEFAULT_SESSION_DIR = DEFAULT_HOST_DIR / "session"
DEFAULT_WATCH_PATHS = ("targets/player-desktop/src",)

CURRENT_FILE = "current.json"
STATUS_FILE = "status.json"
SEQ_FILE = "seq.txt"

FQN_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)+$")
NAMESPACE_RE = re.compile(r"^\s*namespace\s+([A-Za-z_][A-Za-z0-9_.]*)\s*;?")
FN_DECL_RE = re.compile(r"\b(?:pub\s+|priv\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<|\()")
PATCH_META_RE = re.compile(r"\(sig=([0-9]+),\s*([0-9]+)ms\)")


def supported_platform(platform_name: str | None = None) -> bool:
    plat = sys.platform if platform_name is None else platform_name
    return plat == "darwin" or plat.startswith("linux")


def require_supported_platform(platform_name: str | None = None) -> None:
    plat = sys.platform if platform_name is None else platform_name
    if not supported_platform(plat):
        raise ValueError(
            f"Hot-reload `--hot-swap` / `--emit patch-dylib` requires macOS or Linux POSIX hosts (got `{plat}`)"
        )


def dylib_ext(platform_name: str | None = None) -> str:
    plat = sys.platform if platform_name is None else platform_name
    return ".dylib" if plat == "darwin" else ".so"


def validate_def_fqn(fqn: str) -> str:
    cleaned = fqn.strip()
    if not FQN_RE.match(cleaned):
        raise ValueError(
            f"Invalid --def FQN `{fqn}` (expected namespace-qualified identifier like `pe_player_desktop.hot_reload_probe_value`)"
        )
    return cleaned


def safe_filename_token(text: str) -> str:
    return re.sub(r"[^A-Za-z0-9_.-]+", "_", text).strip("._") or "def"


def hot_environment(env: dict[str, str] | None = None, *, dev_cc: str = "libllvm") -> dict[str, str]:
    """Return Venom tool environment configured for fast in-process `--dev` hot-swap builds."""
    merged = release_env.tool_environment(os.environ if env is None else env)
    merged.setdefault("BLOOD_DEV_CC", dev_cc)
    return merged


def store_args(env: dict[str, str] | None = None, *, slot: str = DEFAULT_SLOT, db_dir: Path | None = None) -> list[str]:
    """Return isolated compiler store flags (`--db` when explicitly requested, else `--slot hot`)."""
    e = os.environ if env is None else env
    if db_dir is not None:
        db_dir.mkdir(parents=True, exist_ok=True)
        return ["--db", str(db_dir)]
    env_hot_db = e.get("PE_HOT_DB", "").strip()
    if env_hot_db:
        Path(env_hot_db).mkdir(parents=True, exist_ok=True)
        return ["--db", env_hot_db]
    return ["--slot", slot]


def build_host_command(
    venom: str,
    entry: str,
    out_bin: Path,
    *,
    store_flags: list[str],
    fp_strict: bool = True,
    dev: bool = True,
) -> list[str]:
    cmd = [venom, "build", entry]
    cmd.append("--dev" if dev else "--release")
    cmd.append("--hot-swap")
    if fp_strict:
        cmd.append("--fp-strict")
    cmd.extend(["--lto", "off", "-o", str(out_bin), *store_flags])
    return cmd


def build_patch_command(
    venom: str,
    entry: str,
    def_fqn: str,
    out_dylib: Path,
    *,
    store_flags: list[str],
    fp_strict: bool = True,
) -> list[str]:
    cmd = [venom, "build", entry, "--release"]
    if fp_strict:
        cmd.append("--fp-strict")
    cmd.extend([
        "--emit",
        "patch-dylib",
        "--patch-def",
        validate_def_fqn(def_fqn),
        "-o",
        str(out_dylib),
        *store_flags,
    ])
    return cmd


def parse_patch_compiler_output(stdout: str) -> tuple[str | None, int | None]:
    """Extract `(sig_hash_str, compiler_ms)` from Venom `--emit patch-dylib` stdout."""
    m = PATCH_META_RE.search(stdout or "")
    if not m:
        return None, None
    return m.group(1), int(m.group(2))


def _strip_comments_and_strings(line: str) -> str:
    out: list[str] = []
    in_str = False
    escaped = False
    for idx, ch in enumerate(line):
        if in_str:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == '"':
                in_str = False
                out.append('"')
            continue
        if ch == '"':
            in_str = True
            out.append('"')
        elif ch == "/" and idx + 1 < len(line) and line[idx + 1] == "/":
            break
        else:
            out.append(ch)
    return "".join(out)


HOT_ATTR_RE = re.compile(r"(?:^|\s)@hot_swappable\b")


def discover_hot_swappable_defs_in_text(text: str) -> list[str]:
    """Return every `@hot_swappable` top-level function FQN declared in a `.blood`/`.venom` file."""
    namespace = ""
    pending_hot = False
    found: list[str] = []
    seen: set[str] = set()
    for raw_line in text.splitlines():
        line = _strip_comments_and_strings(raw_line).strip()
        if not line:
            continue
        ns_m = NAMESPACE_RE.match(line)
        if ns_m:
            namespace = ns_m.group(1).rstrip(".")
            pending_hot = False
            continue
        hot_m = HOT_ATTR_RE.search(line)
        if hot_m:
            pending_hot = True
            after = line[hot_m.end():]
            fn_m = FN_DECL_RE.search(after)
            if fn_m:
                fn_name = fn_m.group(1)
                fqn = f"{namespace}.{fn_name}" if namespace else fn_name
                if fqn not in seen:
                    seen.add(fqn)
                    found.append(fqn)
                pending_hot = False
            continue
        if pending_hot:
            if line.startswith("@"):
                continue
            fn_m = FN_DECL_RE.search(line)
            if fn_m:
                fn_name = fn_m.group(1)
                fqn = f"{namespace}.{fn_name}" if namespace else fn_name
                if fqn not in seen:
                    seen.add(fqn)
                    found.append(fqn)
            pending_hot = False
    return found


def discover_hot_swappable_defs(path: Path) -> list[str]:
    try:
        text = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return []
    return discover_hot_swappable_defs_in_text(text)


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def _compiler_pin_sha(workspace: Path) -> str:
    pin = workspace / "scripts/venom.pin"
    return _sha256_file(pin) if pin.is_file() else ""


def _receipt_path(out_bin: Path) -> Path:
    return out_bin.with_name(out_bin.name + ".json")


def _read_json_file(path: Path) -> dict[str, Any] | None:
    if not path.is_file():
        return None
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else None
    except (OSError, ValueError):
        return None


def _atomic_write_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f"{path.name}.tmp.{os.getpid()}")
    tmp.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, path)


def next_sequence(hot_dir: Path) -> int:
    """Allocate a strictly increasing publication sequence number inside `hot_dir`."""
    hot_dir.mkdir(parents=True, exist_ok=True)
    seq = 0
    cur = _read_json_file(hot_dir / CURRENT_FILE)
    if cur and isinstance(cur.get("seq"), int):
        seq = max(seq, cur["seq"])
    seq_file = hot_dir / SEQ_FILE
    if seq_file.is_file():
        try:
            seq = max(seq, int(seq_file.read_text(encoding="utf-8").strip()))
        except (OSError, ValueError):
            pass
    nxt = seq + 1
    tmp = hot_dir / f".{SEQ_FILE}.tmp.{os.getpid()}"
    tmp.write_text(f"{nxt}\n", encoding="utf-8")
    os.replace(tmp, seq_file)
    return nxt


def publish_directive(hot_dir: Path, action: str, *, extra: dict[str, Any] | None = None) -> dict[str, Any]:
    seq = next_sequence(hot_dir)
    payload: dict[str, Any] = {"seq": seq, "action": action}
    if extra:
        payload.update(extra)
    _atomic_write_json(hot_dir / CURRENT_FILE, payload)
    return payload


def publish_patch(
    hot_dir: Path,
    def_fqn: str,
    dylib_path: Path,
    *,
    sig_hash: str | None = None,
    compile_ms: int = 0,
) -> dict[str, Any]:
    extra: dict[str, Any] = {
        "def": def_fqn,
        "dylib": str(Path(dylib_path).resolve()),
        "compileMs": int(compile_ms),
    }
    if sig_hash:
        extra["sigHash"] = str(sig_hash)
    return publish_directive(hot_dir, "patch", extra=extra)


def publish_batch(hot_dir: Path, items: list[dict[str, Any]]) -> dict[str, Any]:
    if len(items) == 1:
        it = items[0]
        return publish_patch(
            hot_dir,
            it["def"],
            Path(it["dylib"]),
            sig_hash=it.get("sigHash"),
            compile_ms=int(it.get("compileMs", 0)),
        )
    normalized = []
    for it in items:
        entry: dict[str, Any] = {
            "def": it["def"],
            "dylib": str(Path(it["dylib"]).resolve()),
            "compileMs": int(it.get("compileMs", 0)),
        }
        if it.get("sigHash"):
            entry["sigHash"] = str(it["sigHash"])
        normalized.append(entry)
    return publish_directive(hot_dir, "patch", extra={"patches": normalized})


def publish_rollback(hot_dir: Path) -> dict[str, Any]:
    return publish_directive(hot_dir, "rollback")


def publish_build_error(hot_dir: Path, message: str) -> dict[str, Any]:
    return publish_directive(hot_dir, "error", extra={"message": message})


def read_status(hot_dir: Path) -> dict[str, Any] | None:
    return _read_json_file(hot_dir / STATUS_FILE)


def wait_for_status(hot_dir: Path, expected_seq: int, *, timeout_s: float = 5.0, poll_s: float = 0.02) -> dict[str, Any] | None:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        st = read_status(hot_dir)
        if st and isinstance(st.get("seq"), int) and st["seq"] >= expected_seq:
            return st
        time.sleep(poll_s)
    return read_status(hot_dir)


def _ensure_macos_signed_without_strip(binary: Path) -> None:
    if sys.platform != "darwin":
        return
    check = subprocess.run(
        ["/usr/bin/codesign", "--verify", "--strict", str(binary)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    if check.returncode == 0:
        return
    subprocess.run(
        ["/usr/bin/codesign", "--force", "--sign", "-", "--identifier", f"org.psychoengine.{binary.name}", str(binary)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )


def build_host(
    *,
    workspace: Path = ROOT,
    entry: str = DEFAULT_ENTRY,
    out_bin: Path = DEFAULT_HOST_BIN,
    slot: str = DEFAULT_SLOT,
    db_dir: Path | None = None,
    force: bool = False,
    fp_strict: bool = True,
    dev: bool = True,
    env: dict[str, str] | None = None,
) -> dict[str, Any]:
    require_supported_platform()
    run_env = hot_environment(env)
    venom = run_env["VENOM_BIN"]
    if not Path(venom).is_file():
        raise FileNotFoundError(f"Venom compiler not found at VENOM_BIN={venom}")

    out_bin = Path(out_bin).resolve()
    out_bin.parent.mkdir(parents=True, exist_ok=True)
    s_flags = store_args(run_env, slot=slot, db_dir=db_dir)
    pin_sha = _compiler_pin_sha(workspace)
    rec_path = _receipt_path(out_bin)
    existing = None if force else _read_json_file(rec_path)

    if (
        existing
        and out_bin.is_file()
        and existing.get("entry") == entry
        and existing.get("storeFlags") == s_flags
        and existing.get("compilerPinSha256") == pin_sha
        and existing.get("dev") == bool(dev)
        and existing.get("fpStrict") == bool(fp_strict)
        and _sha256_file(out_bin) == existing.get("sha256")
    ):
        return {**existing, "binary": str(out_bin), "reused": True}

    cmd = build_host_command(venom, entry, out_bin, store_flags=s_flags, fp_strict=fp_strict, dev=dev)
    print(f"==> [hot] Building resident host ({entry} {'--dev' if dev else '--release'} --hot-swap {' '.join(s_flags)})...", file=sys.stderr)
    t0 = time.monotonic()
    proc = subprocess.run(cmd, cwd=workspace, env=run_env, stdout=sys.stderr, stderr=sys.stderr)
    elapsed_ms = int((time.monotonic() - t0) * 1000)
    release_env.cleanup_publish_locks(out_bin)
    if proc.returncode != 0 or not out_bin.is_file():
        raise RuntimeError(f"Hot-reload host build failed (exit={proc.returncode})")

    os.chmod(out_bin, 0o755)
    _ensure_macos_signed_without_strip(out_bin)
    release_env.cleanup_publish_locks(out_bin)

    record = {
        "schema": 1,
        "entry": entry,
        "binary": str(out_bin),
        "bytes": out_bin.stat().st_size,
        "sha256": _sha256_file(out_bin),
        "storeFlags": s_flags,
        "compilerPinSha256": pin_sha,
        "dev": bool(dev),
        "fpStrict": bool(fp_strict),
        "devCc": run_env.get("BLOOD_DEV_CC", ""),
        "buildMs": elapsed_ms,
        "reused": False,
    }
    _atomic_write_json(rec_path, record)
    return record


def build_patch(
    def_fqn: str,
    *,
    hot_dir: Path = DEFAULT_SESSION_DIR,
    workspace: Path = ROOT,
    entry: str = DEFAULT_ENTRY,
    patch_entry: str | None = None,
    slot: str = DEFAULT_SLOT,
    db_dir: Path | None = None,
    out_dylib: Path | None = None,
    fp_strict: bool = True,
    env: dict[str, str] | None = None,
    seq_hint: int | None = None,
) -> dict[str, Any]:
    require_supported_platform()
    fqn = validate_def_fqn(def_fqn)
    run_env = hot_environment(env)
    venom = run_env["VENOM_BIN"]
    if not Path(venom).is_file():
        raise FileNotFoundError(f"Venom compiler not found at VENOM_BIN={venom}")

    s_flags = store_args(run_env, slot=slot, db_dir=db_dir)
    if out_dylib is None:
        patches_dir = Path(hot_dir).resolve() / "patches"
        patches_dir.mkdir(parents=True, exist_ok=True)
        stamp = seq_hint if seq_hint is not None else int(time.time() * 1000)
        out_dylib = patches_dir / f"gen-{stamp:04d}-{safe_filename_token(fqn)}{dylib_ext()}"
    else:
        out_dylib = Path(out_dylib).resolve()
        out_dylib.parent.mkdir(parents=True, exist_ok=True)

    # Prefer the lightweight zero-arg patch-closure anchor for sub-second compiles when targeting
    # the default desktop player, falling back cleanly to the full entry for unanchored defs.
    effective_patch_entry = patch_entry
    if effective_patch_entry is None and entry == DEFAULT_ENTRY:
        effective_patch_entry = DEFAULT_PATCH_ENTRY
    candidate_entries: list[str] = []
    if effective_patch_entry and effective_patch_entry != entry:
        candidate_entries.append(effective_patch_entry)
    candidate_entries.append(entry)

    used_entry = entry
    proc: subprocess.CompletedProcess[str] | None = None
    wall_ms = 0
    for idx, cand_entry in enumerate(candidate_entries):
        used_entry = cand_entry
        cmd = build_patch_command(venom, cand_entry, fqn, out_dylib, store_flags=s_flags, fp_strict=fp_strict)
        t0 = time.monotonic()
        proc = subprocess.run(cmd, cwd=workspace, env=run_env, text=True, capture_output=True)
        wall_ms = int((time.monotonic() - t0) * 1000)
        release_env.cleanup_publish_locks(out_dylib)
        if proc.returncode == 0 and out_dylib.is_file():
            break
        err_blob = (proc.stderr or "") + (proc.stdout or "")
        is_missing_in_anchor = (
            idx + 1 < len(candidate_entries)
            and ("not found in the closed build graph" in err_blob or "not found" in err_blob)
        )
        if not is_missing_in_anchor:
            break

    assert proc is not None
    sig_hash, compiler_ms = parse_patch_compiler_output(proc.stdout)
    ok = proc.returncode == 0 and out_dylib.is_file()
    return {
        "ok": ok,
        "def": fqn,
        "patchEntry": used_entry,
        "dylib": str(out_dylib),
        "bytes": out_dylib.stat().st_size if ok else 0,
        "sigHash": sig_hash,
        "compilerMs": compiler_ms if compiler_ms is not None else wall_ms,
        "wallMs": wall_ms,
        "exitCode": proc.returncode,
        "stdout": proc.stdout,
        "stderr": proc.stderr,
    }


def query_host_slots(binary: Path) -> dict[str, Any]:
    proc = subprocess.run([str(binary), "--hot-reload-list"], text=True, capture_output=True)
    if proc.returncode != 0:
        raise RuntimeError(f"Host slot query failed (exit={proc.returncode}): {proc.stderr.strip()}")
    return json.loads(proc.stdout)


def snapshot_watch_files(watch_paths: list[Path]) -> dict[Path, tuple[int, int]]:
    """Return `{path: (mtime_ns, size)}` for all `.blood` and `.venom` files under `watch_paths`."""
    snap: dict[Path, tuple[int, int]] = {}
    for root in watch_paths:
        if root.is_file():
            if root.suffix in (".blood", ".venom"):
                try:
                    st = root.stat()
                    snap[root.resolve()] = (st.st_mtime_ns, st.st_size)
                except OSError:
                    pass
        elif root.is_dir():
            for folder, dirnames, files in os.walk(root):
                dirnames[:] = [d for d in dirnames if not d.startswith(".") and d != "target"]
                for name in files:
                    if not (name.endswith(".blood") or name.endswith(".venom")):
                        continue
                    if name.endswith("_tests.blood"):
                        continue
                    p = (Path(folder) / name).resolve()
                    try:
                        st = p.stat()
                        snap[p] = (st.st_mtime_ns, st.st_size)
                    except OSError:
                        pass
    return snap


def diff_watch_snapshots(
    before: dict[Path, tuple[int, int]],
    after: dict[Path, tuple[int, int]],
) -> list[Path]:
    changed = [p for p, meta in after.items() if before.get(p) != meta]
    changed.sort()
    return changed


def resolve_defs_for_changes(
    changed_files: list[Path],
    *,
    explicit_defs: list[str] | None = None,
    registered_slots: set[str] | None = None,
) -> list[str]:
    if explicit_defs:
        return [validate_def_fqn(d) for d in explicit_defs]
    discovered: list[str] = []
    seen: set[str] = set()
    for p in changed_files:
        for fqn in discover_hot_swappable_defs(p):
            if registered_slots is not None and fqn not in registered_slots:
                continue
            if fqn not in seen:
                seen.add(fqn)
                discovered.append(fqn)
    return discovered


def watch_and_reload(
    *,
    workspace: Path = ROOT,
    entry: str = DEFAULT_ENTRY,
    patch_entry: str | None = None,
    out_bin: Path = DEFAULT_HOST_BIN,
    hot_dir: Path = DEFAULT_SESSION_DIR,
    watch_paths: list[Path],
    explicit_defs: list[str] | None = None,
    slot: str = DEFAULT_SLOT,
    db_dir: Path | None = None,
    interval_ms: int = 150,
    no_build: bool = False,
    no_launch: bool = False,
    probe: bool = False,
    force_build: bool = False,
    player_args: list[str] | None = None,
) -> int:
    require_supported_platform()
    hot_dir = Path(hot_dir).resolve()
    hot_dir.mkdir(parents=True, exist_ok=True)
    for stale in (CURRENT_FILE, STATUS_FILE):
        (hot_dir / stale).unlink(missing_ok=True)

    if not no_build:
        host_rec = build_host(
            workspace=workspace,
            entry=entry,
            out_bin=out_bin,
            slot=slot,
            db_dir=db_dir,
            force=force_build,
        )
        print(
            f"[hot] host ready ({'reused' if host_rec.get('reused') else str(host_rec.get('buildMs')) + 'ms'}): {out_bin}",
            file=sys.stderr,
        )
    elif not out_bin.is_file():
        raise FileNotFoundError(f"--no-build set but host binary missing at {out_bin}")

    registered: set[str] | None = None
    try:
        slot_info = query_host_slots(out_bin)
        slot_names = [s["name"] for s in (slot_info.get("slots") or []) if isinstance(s, dict) and s.get("name")]
        registered = set(slot_names)
        print(f"[hot] registered @hot_swappable slots ({len(slot_names)}): {', '.join(slot_names) or '(none)'}", file=sys.stderr)
    except Exception as exc:
        print(f"[hot] note: could not inspect host slots ({exc})", file=sys.stderr)

    child: subprocess.Popen[bytes] | None = None
    stop_requested = False

    def _on_signal(_signum: int, _frame: Any) -> None:
        nonlocal stop_requested
        stop_requested = True

    prev_int = signal.signal(signal.SIGINT, _on_signal)
    prev_term = signal.signal(signal.SIGTERM, _on_signal)

    try:
        if not no_launch:
            launch_env = hot_environment()
            launch_env["PE_HOT_RELOAD_DIR"] = str(hot_dir)
            cmd = [str(out_bin)]
            if probe:
                cmd.append("--hot-reload-probe")
            if player_args:
                cmd.extend(player_args)
            child = subprocess.Popen(cmd, cwd=workspace, env=launch_env)
            print(f"[hot] launched host pid={child.pid} dir={hot_dir}", file=sys.stderr)

        snap = snapshot_watch_files(watch_paths)
        print(f"[hot] watching {len(snap)} source file(s) (interval={interval_ms}ms)...", file=sys.stderr)
        poll_s = max(0.05, interval_ms / 1000.0)
        patch_counter = 0

        while not stop_requested:
            if child is not None:
                rc = child.poll()
                if rc is not None:
                    print(f"[hot] host exited (code={rc})", file=sys.stderr)
                    return rc
            time.sleep(poll_s)
            nxt = snapshot_watch_files(watch_paths)
            changed = diff_watch_snapshots(snap, nxt)
            if not changed:
                continue
            snap = nxt
            defs = resolve_defs_for_changes(changed, explicit_defs=explicit_defs, registered_slots=registered)
            rel_list = ", ".join(str(p.relative_to(workspace)) if p.is_relative_to(workspace) else str(p) for p in changed)
            if not defs:
                print(
                    f"[hot] edited {rel_list} (no matching @hot_swappable defs; host kept alive)",
                    file=sys.stderr,
                )
                continue

            compiled_items: list[dict[str, Any]] = []
            compile_error: str | None = None
            for fqn in defs:
                patch_counter += 1
                res = build_patch(
                    fqn,
                    hot_dir=hot_dir,
                    workspace=workspace,
                    entry=entry,
                    patch_entry=patch_entry,
                    slot=slot,
                    db_dir=db_dir,
                    seq_hint=patch_counter,
                )
                if not res["ok"]:
                    err_text = (res["stderr"] or res["stdout"] or f"exit={res['exitCode']}").strip()
                    compile_error = f"{fqn}: {err_text.splitlines()[0] if err_text else 'compile failed'}"
                    print(f"[hot] compile failed for {fqn} ({res['wallMs']}ms); keeping host alive:\n{err_text}", file=sys.stderr)
                    break
                compiled_items.append({
                    "def": res["def"],
                    "dylib": res["dylib"],
                    "sigHash": res["sigHash"],
                    "compileMs": res["compilerMs"],
                    "wallMs": res["wallMs"],
                })

            if compile_error is not None:
                publish_build_error(hot_dir, compile_error)
                continue

            pub = publish_batch(hot_dir, compiled_items)
            ack = wait_for_status(hot_dir, pub["seq"], timeout_s=3.0)
            total_wall = sum(int(i["wallMs"]) for i in compiled_items)
            def_summary = ", ".join(i["def"] for i in compiled_items)
            if ack and ack.get("seq") == pub["seq"]:
                if ack.get("ok"):
                    print(
                        f"[hot] LIVE gen={ack.get('generation')} seq={pub['seq']} defs=[{def_summary}] "
                        f"build={total_wall}ms swap={ack.get('swapUs')}us",
                        file=sys.stderr,
                    )
                else:
                    print(
                        f"[hot] REJECTED seq={pub['seq']} defs=[{def_summary}] (host alive on gen={ack.get('generation')}): {ack.get('error')}",
                        file=sys.stderr,
                    )
            else:
                print(
                    f"[hot] published seq={pub['seq']} defs=[{def_summary}] build={total_wall}ms (awaiting host poll)",
                    file=sys.stderr,
                )
        return 0
    finally:
        signal.signal(signal.SIGINT, prev_int)
        signal.signal(signal.SIGTERM, prev_term)
        if child is not None and child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def _parse_cli(argv: list[str]) -> argparse.Namespace:
    # Support default `watch` subcommand if user invokes `hot_reload.py --watch ...` directly.
    subcommands = {"build", "patch", "rollback", "slots", "status", "watch"}
    if not argv or (argv[0] not in subcommands and argv[0] not in ("-h", "--help")):
        argv = ["watch", *argv]

    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    def add_common(p: argparse.ArgumentParser) -> None:
        p.add_argument("--workspace", type=Path, default=ROOT, help="Workspace root directory (default: PsychoEngine root)")
        p.add_argument("--entry", default=DEFAULT_ENTRY, help=f"Venom entry target (default: {DEFAULT_ENTRY})")
        p.add_argument("--slot", default=DEFAULT_SLOT, help=f"Isolated Venom store slot (default: {DEFAULT_SLOT})")
        p.add_argument("--db", type=Path, default=None, help="Explicit Venom --db directory (overrides --slot)")

    p_build = sub.add_parser("build", help="Build the resident --dev --hot-swap host binary")
    add_common(p_build)
    p_build.add_argument("-o", "--out", type=Path, default=DEFAULT_HOST_BIN, help="Output host executable path")
    p_build.add_argument("--force", action="store_true", help="Force rebuilding the host even if up-to-date")
    p_build.add_argument("--release", action="store_true", help="Build host with --release instead of --dev")

    p_patch = sub.add_parser("patch", help="Compile a single @hot_swappable definition and publish it")
    add_common(p_patch)
    p_patch.add_argument("--def", dest="def_fqn", required=True, help="Namespace-qualified @hot_swappable function FQN")
    p_patch.add_argument("--patch-entry", default=None, help=f"Zero-arg fast closure anchor entry (default: {DEFAULT_PATCH_ENTRY} for stock player)")
    p_patch.add_argument("--dir", type=Path, default=DEFAULT_SESSION_DIR, help="Hot-reload session directory")
    p_patch.add_argument("-o", "--out", type=Path, default=None, help="Explicit output patch dylib path")
    p_patch.add_argument("--no-publish", action="store_true", help="Compile patch dylib without updating current.json")
    p_patch.add_argument("--wait-status", action="store_true", help="Wait for live host to acknowledge status.json")
    p_patch.add_argument("--timeout", type=float, default=5.0, help="Status wait timeout in seconds (default: 5.0)")

    p_rb = sub.add_parser("rollback", help="Publish an atomic rollback directive to the running host")
    p_rb.add_argument("--dir", type=Path, default=DEFAULT_SESSION_DIR, help="Hot-reload session directory")
    p_rb.add_argument("--wait-status", action="store_true", help="Wait for live host to acknowledge status.json")
    p_rb.add_argument("--timeout", type=float, default=5.0, help="Status wait timeout in seconds (default: 5.0)")

    p_slots = sub.add_parser("slots", help="List @hot_swappable slots compiled into the host binary")
    p_slots.add_argument("--binary", type=Path, default=DEFAULT_HOST_BIN, help="Path to hot-swap host binary")

    p_status = sub.add_parser("status", help="Read latest status.json written by the running host")
    p_status.add_argument("--dir", type=Path, default=DEFAULT_SESSION_DIR, help="Hot-reload session directory")

    p_watch = sub.add_parser("watch", help="Build host, launch it, and live-patch edited @hot_swappable files")
    add_common(p_watch)
    p_watch.add_argument("--patch-entry", default=None, help=f"Zero-arg fast closure anchor entry (default: {DEFAULT_PATCH_ENTRY} for stock player)")
    p_watch.add_argument("-o", "--out", type=Path, default=DEFAULT_HOST_BIN, help="Resident host binary path")
    p_watch.add_argument("--dir", type=Path, default=DEFAULT_SESSION_DIR, help="Hot-reload session directory")
    p_watch.add_argument("--watch", action="append", default=[], help="Source file or directory to watch (repeatable)")
    p_watch.add_argument("--def", dest="defs", action="append", default=[], help="Explicit @hot_swappable FQN to patch (repeatable)")
    p_watch.add_argument("--interval-ms", type=int, default=150, help="Watch poll interval in ms (default: 150)")
    p_watch.add_argument("--force", action="store_true", help="Force initial host rebuild")
    p_watch.add_argument("--no-build", action="store_true", help="Skip initial host build")
    p_watch.add_argument("--no-launch", action="store_true", help="Watch & publish patches without launching host")
    p_watch.add_argument("--probe", action="store_true", help="Launch host in headless --hot-reload-probe mode")
    p_watch.add_argument("player_args", nargs=argparse.REMAINDER, help="Extra arguments forwarded to host (after `--`)")

    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = _parse_cli(sys.argv[1:] if argv is None else argv)
    try:
        if args.command == "build":
            rec = build_host(
                workspace=args.workspace.resolve(),
                entry=args.entry,
                out_bin=args.out,
                slot=args.slot,
                db_dir=args.db,
                force=args.force,
                dev=not args.release,
            )
            print(json.dumps(rec))
            return 0

        if args.command == "patch":
            hot_dir = args.dir.resolve()
            res = build_patch(
                args.def_fqn,
                hot_dir=hot_dir,
                workspace=args.workspace.resolve(),
                entry=args.entry,
                patch_entry=args.patch_entry,
                slot=args.slot,
                db_dir=args.db,
                out_dylib=args.out,
            )
            if not res["ok"]:
                if not args.no_publish:
                    err_line = (res["stderr"] or res["stdout"] or "compile failed").strip().splitlines()[0]
                    publish_build_error(hot_dir, f"{res['def']}: {err_line}")
                print(json.dumps(res))
                return 1
            if not args.no_publish:
                pub = publish_patch(
                    hot_dir,
                    res["def"],
                    Path(res["dylib"]),
                    sig_hash=res.get("sigHash"),
                    compile_ms=res["compilerMs"],
                )
                res["publication"] = pub
                if args.wait_status:
                    res["status"] = wait_for_status(hot_dir, pub["seq"], timeout_s=args.timeout)
            print(json.dumps(res))
            return 0

        if args.command == "rollback":
            hot_dir = args.dir.resolve()
            pub = publish_rollback(hot_dir)
            out: dict[str, Any] = {"ok": True, "publication": pub}
            if args.wait_status:
                out["status"] = wait_for_status(hot_dir, pub["seq"], timeout_s=args.timeout)
            print(json.dumps(out))
            return 0

        if args.command == "slots":
            print(json.dumps(query_host_slots(args.binary.resolve())))
            return 0

        if args.command == "status":
            st = read_status(args.dir.resolve())
            print(json.dumps(st if st is not None else {"ok": False, "error": "no status.json yet"}))
            return 0 if st is not None else 1

        if args.command == "watch":
            ws = args.workspace.resolve()
            raw_watches = args.watch or list(DEFAULT_WATCH_PATHS)
            watch_paths = [
                (Path(w) if Path(w).is_absolute() else (ws / w)).resolve()
                for w in raw_watches
            ]
            forwarded = list(args.player_args)
            if forwarded and forwarded[0] == "--":
                forwarded = forwarded[1:]
            return watch_and_reload(
                workspace=ws,
                entry=args.entry,
                patch_entry=args.patch_entry,
                out_bin=args.out,
                hot_dir=args.dir,
                watch_paths=watch_paths,
                explicit_defs=args.defs or None,
                slot=args.slot,
                db_dir=args.db,
                interval_ms=args.interval_ms,
                no_build=args.no_build,
                no_launch=args.no_launch,
                probe=args.probe,
                force_build=args.force,
                player_args=forwarded,
            )
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as exc:
        print(f"hot-reload failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
