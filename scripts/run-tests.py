#!/usr/bin/env python3
"""Manifest-driven test tier runner for Pure-Venom PsychoEngine."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import fnmatch
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.dont_write_bytecode = True
import release_env
import work_folder

ROOT = Path(__file__).resolve().parents[1]
MANIFEST_PATH = ROOT / "tests" / "manifest.json"
# Modules that something else imports or starts. On its own such a file does
# nothing, or waits for settings that never come.
NOT_TESTS = {"runtime", "helper"}
# What a test prints when it leaves something out: "SKIPPED the browser run, ...",
# or the count that unittest and node --test give.
SKIPPED = re.compile(r"^SKIPPED .+|\bskipped=[1-9]\d*|^\S+ skipped [1-9]\d*$", re.MULTILINE)


def load_manifest():
    return json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))


def select_entries(manifest, tiers, patterns):
    selected = []
    for name, meta in sorted(manifest["files"].items()):
        if tiers and meta["tier"] not in tiers:
            continue
        if patterns and not any(fnmatch.fnmatch(name, p) or p in name for p in patterns):
            continue
        selected.append((name, meta))
    return selected


def _prepend_path(parts, directory):
    if not directory:
        return
    d = str(directory)
    if Path(d).is_dir() and d not in parts:
        parts.insert(0, d)


def resolve_test_environment(raw_env):
    """Resolve Venom, Node, Playwright, and platform tool paths once per runner invocation."""
    env = release_env.tool_environment(raw_env)
    home = Path(env.get("HOME") or env.get("USERPROFILE") or Path.home())
    parts = [p for p in env.get("PATH", "").split(os.pathsep) if p]

    if os.name == "nt":
        env.setdefault("PYTHONUTF8", "1")
        if (ROOT / "target/native/dxcompiler.dll").is_file():
            _prepend_path(parts, ROOT / "target/native")
        if not shutil.which("python3", path=os.pathsep.join(parts)):
            _prepend_path(parts, ROOT / "scripts/windows")
        local_app = Path(env.get("LOCALAPPDATA") or (home / "AppData/Local"))
        win_browser = local_app / "PsychoEngine/browser"
    else:
        win_browser = None

    if not shutil.which("node", path=os.pathsep.join(parts)):
        node_dirs = []
        if win_browser is not None and win_browser.is_dir():
            node_dirs.extend(sorted(win_browser.glob("v1/node-*/node-*"), reverse=True))
        mac_browser = home / "Library/Caches/PsychoEngine/browser"
        if mac_browser.is_dir():
            node_dirs.extend(sorted(mac_browser.glob("v1/node-*/node-*/bin"), reverse=True))
        node_dirs.append(home / ".cache/codex-runtimes/codex-primary-runtime/dependencies/node/bin")
        node_exe = "node.exe" if os.name == "nt" else "node"
        for cand in node_dirs:
            if (cand / node_exe).is_file():
                _prepend_path(parts, cand)
                break

    env["PATH"] = os.pathsep.join(parts)

    if not env.get("NODE_LIB") and not (ROOT / "node_modules/playwright").is_dir():
        cached = home / ".cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules"
        if (cached / "playwright/index.mjs").is_file():
            env["NODE_LIB"] = str(cached)

    if not env.get("CHROMIUM"):
        pw_cache = home / "Library/Caches/ms-playwright"
        if pw_cache.is_dir():
            apps = sorted(
                pw_cache.glob(
                    "chromium-*/chrome-mac-*/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
                )
            )
            for app in reversed(apps):
                if app.is_file() and os.access(app, os.X_OK):
                    env["CHROMIUM"] = str(app)
                    break

    if not env.get("DEFAULT_GPU"):
        env["DEFAULT_GPU"] = "0" if sys.platform.startswith("linux") else "1"

    env["_PE_WITH_ENV"] = "1"
    return env


def command_for(name, meta, *, node_bin="node"):
    rel = [f"tests/{name}", *meta.get("run", [])]
    if name.endswith(".mjs"):
        if meta["tier"] == "unit-node" or name.endswith(".test.mjs"):
            return [node_bin, "--test", *rel]
        return [node_bin, *rel]
    if name.endswith(".py"):
        return [sys.executable, "-B", *rel]
    return None


def run(cmd, env, timeout, cwd=ROOT):
    """Exit code, error output and full output of one test. One that takes too long has failed, the rest still run."""
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=timeout,
        )
        code, out, err = proc.returncode, proc.stdout, proc.stderr
    except subprocess.TimeoutExpired as late:
        code, out, err = f"none, stopped after {timeout} s", late.stdout or b"", late.stderr or b""
    out, err = (text.decode("utf-8", errors="replace") for text in (out, err))
    return code, err or out, out + "\n" + err


def side_by_side(items, workers, start, report):
    """Runs end-to-end tests next to each other, the longest first. A test that keeps the graphics chip or
    the processor busy by itself names it as `heavy` in the manifest, and no two such tests meet on one of
    them. Gives back the items that failed in company."""
    waiting = sorted(items, key=lambda item: (not item[1].get("heavy"), -item[1].get("seconds", 0), item[0]))
    turn = threading.Condition()
    busy = set()
    again = []

    def work():
        while True:
            with turn:
                while True:
                    item = next((i for i in waiting if i[1].get("heavy") not in busy), None)
                    if item is not None or not waiting:
                        break
                    turn.wait()
                if item is None:
                    return
                waiting.remove(item)
                name, meta, cmd = item
                busy.update([meta["heavy"]] if "heavy" in meta else [])
            try:
                result = start(name, cmd, meta.get("seconds", 0), company=True)
            finally:
                with turn:
                    busy.discard(meta.get("heavy"))
                    turn.notify_all()
            with turn:
                if result[0] == 0:
                    report(name, meta, *result)
                else:
                    again.append(item)
                    print(f"AGAIN [{meta['tier']}] tests/{name} failed in company ({result[3]:.2f}s)")
                    for line in result[1].strip().splitlines()[-15:]:
                        print(f"  | {line}")
                    sys.stdout.flush()

    with ThreadPoolExecutor(max_workers=workers) as pool:
        for future in [pool.submit(work) for _ in range(workers)]:
            future.result()
    return sorted(again)


def run_venom_tier(args, base_env):
    env = dict(base_env)
    if args.dev and sys.platform == "darwin":
        env.setdefault("BLOOD_DEV_BACKEND", "llvm")
        if env.get("BLOOD_LIBLLVM") and not env.get("BLOOD_CC"):
            env.setdefault("BLOOD_TEST_CC", "libllvm")
    elif not args.dev:
        # Venom v18 supports opt-in release verdict caching for pure tests.
        env.setdefault("BLOOD_TEST_RELEASE_VERDICTS", "1")
    if args.vm:
        env["BLOOD_TEST_VM"] = "1"
    store_args = release_env.venom_store_args(env, slot="test")
    targets = ["packages/", "plugins/", "ffi/", "targets/pe", "targets/player-desktop", "targets/player-web", "targets/kernel-yard", "targets/author-worker"]
    mode_flag = "--dev" if args.dev else "--release"
    cmd = [env["VENOM_BIN"], "test", mode_flag, *store_args, f"--timeout={args.timeout}"]
    if args.engine:
        cmd.extend(["--engine", args.engine])
    cmd.extend(targets)
    for pat in args.filter:
        cmd.extend(["-k", pat])
    for tag in args.tag:
        cmd.extend(["--tag", tag])
    for tag in args.skip_tag:
        cmd.extend(["--skip-tag", tag])
    if args.dry_run:
        prefix = "BLOOD_TEST_VM=1 " if args.vm else ""
        print(prefix + " ".join(cmd))
        return True
    t0 = time.monotonic()
    # Venom stops each test by itself. This only ends a run that hangs as a whole.
    code, out, _ = run(cmd, env, max(4 * args.timeout, 600), cwd=ROOT)
    dt = time.monotonic() - t0
    label = f"venom:{'dev' if args.dev else 'release'}" + (":vm" if args.vm or args.engine == "vm" else "")
    if code == 0:
        print(f"PASS [{label}] workspace ({dt:.2f}s)")
        return True
    print(f"FAIL [{label}] workspace (rc={code}, {dt:.2f}s)", file=sys.stderr)
    for line in out.strip().splitlines()[-20:]:
        print(f"  | {line}", file=sys.stderr)
    return False


def prepare_player(env):
    """Reuse the current non-threaded client. Build it once before Node fans out."""
    import player_sources
    target = ROOT / "target" / "client"
    binary = target / "player_bg.wasm"
    adapter = target / "player.js"
    if binary.is_file() and adapter.is_file() and (target / "transfer.wasm").is_file():
        # The mark names the player's own sources. The compiler, the scripts and the decoder beside the
        # player have none, so they are compared by date.
        built = binary.stat().st_mtime_ns
        others = [ROOT / "scripts" / name for name in ("venom.pin", "wasm.sh", "wasm_stage.py", "transfer.py")]
        others += [ROOT / "web" / "transfer.mjs", *(ROOT / "tools" / "transfer").rglob("*.blood")]
        if all(p.stat().st_mtime_ns <= built for p in others) and player_sources.compare(binary) == "same" \
                and adapter.read_bytes() == (ROOT / "web" / "player.mjs").read_bytes():
            return 0
    command = ["sh", "scripts/wasm.sh", "web"]
    return subprocess.call(command, env={**env, "PE_WEB_THREADS": "0"}, cwd=ROOT)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tier",
        action="append",
        choices=["venom", "unit-node", "unit-py", "e2e", "runtime", "plugins", "helper"],
        help="Tier(s) to list or execute (may be repeated).",
    )
    parser.add_argument(
        "--filter",
        action="append",
        default=[],
        help="Substring or glob filter on filename or Venom test name (may be repeated).",
    )
    parser.add_argument(
        "--tag",
        action="append",
        default=[],
        help="Include only Venom tests carrying this @tag (may be repeated).",
    )
    parser.add_argument(
        "--skip-tag",
        action="append",
        default=[],
        help="Skip Venom tests carrying this @tag, e.g. soak or gpu-bench (may be repeated).",
    )
    parser.add_argument("--list", action="store_true", help="List matching tests and exit.")
    parser.add_argument("--dry-run", action="store_true", help="Print commands without executing.")
    parser.add_argument("--fail-fast", action="store_true", help="Stop on first failure.")
    parser.add_argument("--dev", action="store_true", help="Run Venom tests with --dev (fast MAP_JIT without -O3).")
    parser.add_argument("--vm", action="store_true", help="Enable BLOOD_TEST_VM=1 fast VM lane for pure Venom tests.")
    parser.add_argument(
        "--engine",
        choices=["native", "vm"],
        default=None,
        help="Explicit Venom test execution engine (`--engine vm` for pure caps: [] packages).",
    )
    parser.add_argument("--timeout", type=int, default=180, help="Per-test timeout in seconds.")
    parser.add_argument(
        "-j", "--jobs",
        type=int,
        default=min(8, os.cpu_count() or 4),
        help="Parallel workers for unit-node/unit-py tests (1 = strictly serial).",
    )
    parser.add_argument(
        "--e2e-jobs",
        type=int,
        default=min(4, max(1, (os.cpu_count() or 4) // 3)),
        help="End-to-end tests to run side by side (1 = one after another). One that fails in company "
        "runs again alone, and only that result counts.",
    )
    parser.add_argument("--prepare-player", action="store_true", help="Ensure the browser test player is built, then exit.")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be >= 1")
    if args.e2e_jobs < 1:
        parser.error("--e2e-jobs must be >= 1")
    if args.prepare_player:
        return prepare_player(os.environ)

    tiers = args.tier or ["unit-node", "unit-py"]
    run_venom = "venom" in tiers
    manifest_tiers = [t for t in tiers if t != "venom"]

    manifest = load_manifest()
    entries = select_entries(manifest, manifest_tiers, args.filter) if manifest_tiers else []

    if args.list:
        if run_venom:
            print(f"{'venom':12s} {'blood/{packages,plugins,ffi,targets}':42s} requires=venom")
        for name, meta in entries:
            req = ",".join(meta["requires"]) or "-"
            print(f"{meta['tier']:12s} {name:42s} requires={req}")
        print(f"Total: {len(entries) + int(run_venom)}")
        return 0

    skipped = [name for name, meta in entries if meta["tier"] in NOT_TESTS]
    if skipped:
        entries = [e for e in entries if e[1]["tier"] not in NOT_TESTS]
        print(f"Not tests by themselves, skipped: {', '.join(skipped)}", file=sys.stderr)
    by_hand = [name for name, meta in entries if "args" in meta["requires"]]
    if by_hand:
        entries = [e for e in entries if e[0] not in by_hand]
        print(f"Need arguments, not run: {', '.join(by_hand)}", file=sys.stderr)
    elsewhere = [name for name, meta in entries if "windows" in meta["requires"] and sys.platform != "win32"]
    if elsewhere:
        entries = [e for e in entries if e[0] not in elsewhere]
        print(f"Need Windows, not run: {', '.join(elsewhere)}", file=sys.stderr)
    # `needs` names files that no ordinary build makes, each with the command that does. A table of
    # commands by system names the systems that need the file.
    for name, meta in list(entries):
        for path, command in meta.get("needs", {}).items():
            if isinstance(command, dict):
                command = command.get(sys.platform)
            if command and not args.dry_run and not (ROOT / path).exists():
                entries = [e for e in entries if e[0] != name]
                print(f"Needs {path}, not run: {name}. Make it with: {command}", file=sys.stderr)
                break
    if not entries and not run_venom:
        print("No tests matched selection.", file=sys.stderr)
        return 2

    base_env = resolve_test_environment(os.environ)
    if not args.dry_run:
        base_env = work_folder.own(base_env)
    node_bin = shutil.which("node", path=base_env.get("PATH")) or "node"
    if not args.dry_run and any(meta["tier"] == "unit-node" and "wasm-player" in meta["requires"] for _, meta in entries):
        if prepare_player(base_env):
            return 1
    passed = partly = 0
    failed = []
    start_all = time.monotonic()

    if run_venom:
        if run_venom_tier(args, base_env):
            passed += 1
        else:
            failed.append("venom:blood")
            if args.fail_fast:
                entries = []

    if entries:
        runnable = []
        for name, meta in entries:
            cmd = command_for(name, meta, node_bin=node_bin)
            if cmd is not None:
                runnable.append((name, meta, cmd))

        # Batch pure unit-node .mjs files into a single `node --test` invocation and run
        # unit-py in parallel unless serial mode (`-j 1`) or `--fail-fast` is requested.
        if args.jobs > 1 and not args.fail_fast:
            batch_node = [
                (name, meta)
                for name, meta, _ in runnable
                if meta["tier"] == "unit-node" and name.endswith(".mjs") and not meta.get("run")
            ]
            if len(batch_node) <= 1:
                batch_node = []
            batch_names = {name for name, _ in batch_node}
            parallel_items = [
                item for item in runnable
                if item[0] not in batch_names and item[1]["tier"] in ("unit-py", "unit-node")
            ]
            serial_items = [
                item for item in runnable
                if item[0] not in batch_names and item[1]["tier"] not in ("unit-py", "unit-node")
            ]
        else:
            batch_node = []
            parallel_items = []
            serial_items = runnable

        if args.dry_run:
            if batch_node:
                conc = max(1, min(args.jobs, len(batch_node)))
                print(" ".join([node_bin, "--test", f"--test-concurrency={conc}", *(f"tests/{n}" for n, _ in batch_node)]))
            for _, _, cmd in parallel_items + serial_items:
                print(" ".join(cmd))
            return 0

        with tempfile.TemporaryDirectory(
            dir=ROOT / "target" if (ROOT / "target").is_dir() else None,
            prefix="pe-run-tests-",
        ) as tmp:
            tmp_path = Path(tmp)

            def _run_one(name, cmd, seconds=0, company=False):
                state_dir = tmp_path / (name.replace("/", "_").replace(".", "_") + "-state" + "-company" * company)
                state_dir.mkdir(parents=True, exist_ok=True)
                env = {
                    **base_env,
                    "ENGINE_STATE": str(state_dir),
                    "PYTHONDONTWRITEBYTECODE": "1",
                }
                t0 = time.monotonic()
                # `seconds` in the manifest is for a test that takes longer than most.
                limit = max(args.timeout, seconds)
                code, out, everything = run(cmd, env, 3 * limit if company else limit)
                return code, out, everything, time.monotonic() - t0

            def _run_node_batch(batch):
                state_dir = tmp_path / "unit-node-batch-state"
                state_dir.mkdir(parents=True, exist_ok=True)
                env = {
                    **base_env,
                    "ENGINE_STATE": str(state_dir),
                    "PYTHONDONTWRITEBYTECODE": "1",
                }
                conc = max(1, min(args.jobs, len(batch)))
                cmd = [
                    node_bin,
                    "--test",
                    f"--test-concurrency={conc}",
                    *(f"tests/{name}" for name, _ in batch),
                ]
                t0 = time.monotonic()
                code, out, everything = run(cmd, env, max(args.timeout, 300))
                return code, out, everything, time.monotonic() - t0

            def _report_single(name, meta, code, out, everything, dt):
                nonlocal passed, partly
                if code == 0:
                    passed += 1
                    left_out = SKIPPED.findall(everything)
                    partly += bool(left_out)
                    print(f"PASS [{meta['tier']}] tests/{name} ({dt:.2f}s)", flush=True)
                    for line in left_out:
                        print(f"  | {line}")
                    return True
                failed.append(name)
                print(f"FAIL [{meta['tier']}] tests/{name} (rc={code}, {dt:.2f}s)", file=sys.stderr)
                for line in out.strip().splitlines()[-15:]:
                    print(f"  | {line}", file=sys.stderr)
                return False

            if batch_node or parallel_items:
                # Submit longest-pole Python tests first so total wall time tracks the single
                # longest test while still reporting results in deterministic sorted order.
                slow_first = {"unit/release_venom.py": 0, "unit/release_driver.py": 1, "unit/cross_build.py": 2}
                submit_order = sorted(
                    parallel_items,
                    key=lambda item: (slow_first.get(item[0], 10), item[0]),
                )
                pool_size = min(args.jobs, len(parallel_items) + (1 if batch_node else 0))
                with ThreadPoolExecutor(max_workers=max(1, pool_size)) as pool:
                    batch_fut = pool.submit(_run_node_batch, batch_node) if batch_node else None
                    fut_by_name = {
                        name: pool.submit(_run_one, name, cmd, meta.get("seconds", 0))
                        for name, meta, cmd in submit_order
                    }
                    item_futs = [(name, meta, fut_by_name[name]) for name, meta, _ in parallel_items]

                    if batch_fut is not None:
                        code, out, everything, dt = batch_fut.result()
                        if code == 0:
                            passed += len(batch_node)
                            left_out = SKIPPED.findall(everything)
                            partly += bool(left_out)
                            print(f"PASS [unit-node] {len(batch_node)} files via node --test ({dt:.2f}s)")
                            for line in left_out:
                                print(f"  | {line}")
                        else:
                            failed_in_batch = []
                            for bname, _ in batch_node:
                                rel = f"tests/{bname}"
                                if (
                                    f"\u2716 {rel}" in everything
                                    or re.search(rf"^not ok \d+ - .*{re.escape(rel)}$", everything, re.MULTILINE)
                                    or f"test at {rel}" in everything
                                ):
                                    failed_in_batch.append(bname)
                            if not failed_in_batch:
                                failed_in_batch = ["unit-node:batch"]
                            passed += max(0, len(batch_node) - len(failed_in_batch))
                            failed.extend(failed_in_batch)
                            print(
                                f"FAIL [unit-node] {len(failed_in_batch)}/{len(batch_node)} failed via node --test "
                                f"(rc={code}, {dt:.2f}s): {', '.join(failed_in_batch)}",
                                file=sys.stderr,
                            )
                            for line in everything.strip().splitlines()[-30:]:
                                print(f"  | {line}", file=sys.stderr)

                    for name, meta, fut in item_futs:
                        code, out, everything, dt = fut.result()
                        _report_single(name, meta, code, out, everything, dt)

            # A test that is heavy on "everything" checks that a game keeps pace, so it gets no company at all.
            company = [item for item in serial_items if item[1]["tier"] == "e2e" and item[1].get("heavy") != "everything"]
            if args.e2e_jobs > 1 and len(company) > 1 and not args.fail_fast:
                again = side_by_side(company, args.e2e_jobs, _run_one, _report_single)
                serial_items = [item for item in serial_items if item not in company] + again
            for name, meta, cmd in serial_items:
                code, out, everything, dt = _run_one(name, cmd, meta.get("seconds", 0))
                if not _report_single(name, meta, code, out, everything, dt) and args.fail_fast:
                    break

    total_dt = time.monotonic() - start_all
    part = f" ({partly} in part)" if partly else ""
    print(f"Summary: {passed} passed{part}, {len(failed)} failed ({total_dt:.2f}s)")
    if failed:
        print("Failed:", ", ".join(failed), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
