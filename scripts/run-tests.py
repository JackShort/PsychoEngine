#!/usr/bin/env python3
"""Manifest-driven test tier runner for PsychoEngine."""
import argparse
import fnmatch
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
MANIFEST_PATH = ROOT / "tests" / "manifest.json"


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
    rel = f"tests/{name}"
    # Windows cannot start a shell script by its path. Git Bash puts sh on PATH.
    with_env = ["sh", "scripts/with-env"] if os.name == "nt" else ["./scripts/with-env"]
    if name.endswith(".mjs"):
        if meta["tier"] == "unit-node" or name.endswith(".test.mjs"):
            return [*with_env, "node", "--test", rel]
        return [*with_env, "node", rel]
    if name.endswith(".py"):
        return [*with_env, sys.executable, "-B", rel]
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tier",
        action="append",
        choices=["unit-node", "unit-py", "e2e", "runtime", "plugin-sdk", "helper"],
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
    args = parser.parse_args()

    manifest = load_manifest()
    tiers = args.tier or ["unit-node", "unit-py"]
    entries = select_entries(manifest, tiers, args.filter)

    if args.list:
        for name, meta in entries:
            req = ",".join(meta["requires"]) or "-"
            print(f"{meta['tier']:12s} {name:42s} requires={req}")
        print(f"Total: {len(entries)}")
        return 0

    if not entries:
        print("No tests matched selection.", file=sys.stderr)
        return 2

    passed = 0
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
            proc = subprocess.run(
                cmd,
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=args.timeout,
            )
            dt = time.monotonic() - t0
            if proc.returncode == 0:
                passed += 1
                print(f"PASS [{meta['tier']}] tests/{name} ({dt:.2f}s)")
            else:
                failed.append(name)
                print(f"FAIL [{meta['tier']}] tests/{name} (rc={proc.returncode}, {dt:.2f}s)", file=sys.stderr)
                tail = (proc.stderr or proc.stdout or "").strip().splitlines()[-15:]
                for line in tail:
                    print(f"  | {line}", file=sys.stderr)
                if args.fail_fast:
                    break

    if args.dry_run:
        return 0

    total_dt = time.monotonic() - start_all
    print(f"Summary: {passed} passed, {len(failed)} failed ({total_dt:.2f}s)")
    if failed:
        print("Failed:", ", ".join(failed), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
