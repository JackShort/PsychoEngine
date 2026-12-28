#!/usr/bin/env python3
"""Manifest-driven test tier runner for PsychoEngine."""
import argparse
import fnmatch
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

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


def command_for(name, meta):
    rel = [f"tests/{name}", *meta.get("run", [])]
    # Windows cannot start a shell script by its path. Git Bash puts sh on PATH.
    with_env = ["sh", "scripts/with-env"] if os.name == "nt" else ["./scripts/with-env"]
    if name.endswith(".mjs"):
        if meta["tier"] == "unit-node" or name.endswith(".test.mjs"):
            return [*with_env, "node", "--test", *rel]
        return [*with_env, "node", *rel]
    if name.endswith(".py"):
        return [*with_env, sys.executable, "-B", *rel]
    return None


def run(cmd, env, timeout):
    """Exit code, error output and full output of one test. One that takes too long has failed, the rest still run."""
    try:
        proc = subprocess.run(
            cmd,
            cwd=ROOT,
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


def prepare_player():
    """Share one current browser build across all Node suites."""
    target = ROOT / "target" / "client"
    binary, adapter = target / "player_bg.wasm", target / "player.js"
    decoder = target / "transfer.wasm"
    if binary.is_file() and adapter.is_file() and decoder.is_file():
        built = min(p.stat().st_mtime_ns for p in (binary, adapter, decoder))
        inputs = ["Cargo.lock", "Cargo.toml", "rust-toolchain.toml", "scripts/wasm.sh", "scripts/transfer.sh", "scripts/release_env.py"]
        if all((ROOT / name).stat().st_mtime_ns <= built for name in inputs):
            files = (p for root in ("crates", "plugins") for p in (ROOT / root).rglob("*")
                     if p.suffix in {".rs", ".wgsl", ".toml"})
            if all(p.stat().st_mtime_ns <= built for p in files):
                return 0
    return subprocess.call(["sh", "scripts/wasm.sh", "web"], cwd=ROOT,
                           env={**os.environ, "PE_WEB_THREADS": "0"})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tier",
        action="append",
        choices=["unit-node", "unit-py", "e2e", "runtime", "plugins", "helper"],
        help="Tier(s) to list or execute (may be repeated).",
    )
    parser.add_argument(
        "--filter",
        action="append",
        default=[],
        help="Substring or glob filter on filename (may be repeated).",
    )
    parser.add_argument("--list", action="store_true", help="List matching tests and exit.")
    parser.add_argument("--dry-run", action="store_true", help="Print commands without executing.")
    parser.add_argument("--fail-fast", action="store_true", help="Stop on first failure.")
    parser.add_argument("--timeout", type=int, default=180, help="Per-test timeout in seconds.")
    parser.add_argument("--prepare-player", action="store_true", help="Ensure the browser test player is built, then exit.")
    args = parser.parse_args()
    if args.prepare_player:
        return prepare_player()

    manifest = load_manifest()
    tiers = args.tier or ["unit-node", "unit-py"]
    entries = select_entries(manifest, tiers, args.filter)

    if args.list:
        for name, meta in entries:
            req = ",".join(meta["requires"]) or "-"
            print(f"{meta['tier']:12s} {name:42s} requires={req}")
        print(f"Total: {len(entries)}")
        return 0

    skipped = [name for name, meta in entries if meta["tier"] in NOT_TESTS]
    if skipped:
        entries = [e for e in entries if e[1]["tier"] not in NOT_TESTS]
        print(f"Not tests by themselves, skipped: {', '.join(skipped)}", file=sys.stderr)
    by_hand = [name for name, meta in entries if "args" in meta["requires"]]
    if by_hand:
        entries = [e for e in entries if e[0] not in by_hand]
        print(f"Need arguments, not run: {', '.join(by_hand)}", file=sys.stderr)
    if not entries:
        print("No tests matched selection.", file=sys.stderr)
        return 2

    if not args.dry_run and any(meta["tier"] == "unit-node" and "wasm-player" in meta["requires"] for _, meta in entries):
        if prepare_player():
            return 1
    passed = partly = 0
    failed = []
    start_all = time.monotonic()

    with tempfile.TemporaryDirectory(dir=ROOT / "target" if (ROOT / "target").is_dir() else None, prefix="pe-run-tests-") as tmp:
        for name, meta in entries:
            cmd = command_for(name, meta)
            if cmd is None:
                continue
            if args.dry_run:
                print(" ".join(cmd))
                continue
            state_dir = Path(tmp) / (name.replace("/", "_").replace(".", "_") + "-state")
            state_dir.mkdir(parents=True, exist_ok=True)
            env = {
                **os.environ,
                "ENGINE_STATE": str(state_dir),
                "PYTHONDONTWRITEBYTECODE": "1",
            }
            t0 = time.monotonic()
            code, out, everything = run(cmd, env, args.timeout)
            dt = time.monotonic() - t0
            if code == 0:
                passed += 1
                left_out = SKIPPED.findall(everything)
                partly += bool(left_out)
                print(f"PASS [{meta['tier']}] tests/{name} ({dt:.2f}s)")
                for line in left_out:
                    print(f"  | {line}")
            else:
                failed.append(name)
                print(f"FAIL [{meta['tier']}] tests/{name} (rc={code}, {dt:.2f}s)", file=sys.stderr)
                for line in out.strip().splitlines()[-15:]:
                    print(f"  | {line}", file=sys.stderr)
                if args.fail_fast:
                    break

    if args.dry_run:
        return 0

    total_dt = time.monotonic() - start_all
    part = f" ({partly} in part)" if partly else ""
    print(f"Summary: {passed} passed{part}, {len(failed)} failed ({total_dt:.2f}s)")
    if failed:
        print("Failed:", ", ".join(failed), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
